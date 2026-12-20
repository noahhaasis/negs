import Foundation
import Metal
import os

/// How much the engine may use: Android's `MemoryPolicy.kt`, measured from
/// this device. It reaches the in-process engine the way Android's reaches
/// the helper, as environment variables, so `apply()` must run before the
/// engine opens.
///
/// What iOS adds: GPU memory counts against the app's own memory limit
/// (`phys_footprint`), and Metal says how much it can use well
/// (`recommendedMaxWorkingSetSize`). The GPU budget is the smaller of that and
/// two fifths of the app's limit, as Android takes two fifths of the RAM.
struct MemoryPolicy {
    let totalBytes: UInt64
    /// The app's dirty-memory limit at launch: footprint + what's left.
    let appLimitBytes: UInt64
    let metalWorkingSetBytes: UInt64
    let gpuBudgetMiB: UInt64
    let diffusionGridBudgetBytes: UInt64
    let previewLongSide: Int
    let maxPreviewSourcePixels: Int
    let exportTilePixels: Int
    let exportMaxHalo: Int

    private static let mib: UInt64 = 1 << 20
    private static let gib: UInt64 = 1 << 30
    /// Phone working-copy ceiling (Android's, and `web/app.js` `MAX_PIXELS`).
    static let maxPreviewPixels = 4_400_000

    /// `screenLongSide` in pixels (the window scene's `screen.nativeBounds`).
    static func measure(screenLongSide: Int) -> MemoryPolicy {
        let total = ProcessInfo.processInfo.physicalMemory
        let footprint = UInt64(max(Footprint.now().current, 0))
        // 0 where the process has no limit (the simulator): then the RAM.
        let available = UInt64(os_proc_available_memory())
        let limit = available > 0 ? footprint + available : total
        let metal = MTLCreateSystemDefaultDevice()?.recommendedMaxWorkingSetSize ?? 0
        let share = limit * 2 / 5
        let gpu = metal > 0 ? min(metal, share) : share
        // Android's tiers, by RAM: below 5 GiB is a budget phone.
        let small = total < 5 * gib
        return MemoryPolicy(
            totalBytes: total,
            appLimitBytes: limit,
            metalWorkingSetBytes: metal,
            gpuBudgetMiB: gpu / mib,
            diffusionGridBudgetBytes: total < 6 * gib ? 160 * mib : total < 10 * gib ? 512 * mib : 0,
            previewLongSide: small ? min(max(screenLongSide, 1024), 1600) : min(max(screenLongSide, 1024), 2560),
            maxPreviewSourcePixels: small ? 2_200_000 : maxPreviewPixels,
            exportTilePixels: small ? 2_200_000 : 4_500_000,
            exportMaxHalo: small ? 128 : 256
        )
    }

    /// The engine's environment for this policy (Android's `environment()`).
    var environment: [String: String] {
        var env = [
            "SPEKTRAFILM_WGPU_MEMORY_LIMIT_MB": String(gpuBudgetMiB),
            "SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS": String(maxPreviewSourcePixels),
            "SPEKTRAFILM_PREVIEW_RGBA8": "1",
        ]
        if diffusionGridBudgetBytes > 0 {
            env["SPEKTRAFILM_DIFFUSION_GRID_BUDGET"] = String(diffusionGridBudgetBytes)
        }
        return env
    }

    func apply() {
        for (key, value) in environment { setenv(key, value, 1) }
    }

    var summary: String {
        "RAM \(totalBytes / Self.mib) MiB, app limit \(appLimitBytes / Self.mib) MiB, Metal \(metalWorkingSetBytes / Self.mib) MiB"
            + " → GPU budget \(gpuBudgetMiB) MiB, preview ≤\(maxPreviewSourcePixels / 1000) kpx, tiles \(exportTilePixels / 1000) kpx"
    }
}

/// What iOS counts against the app's limit, from `task_vm_info`.
struct Footprint {
    let current: Int64
    /// Highest footprint since launch (the kernel's ledger).
    let peak: Int64
    let remaining: UInt64

    static func now() -> Footprint {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let status = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard status == KERN_SUCCESS else { return Footprint(current: -1, peak: -1, remaining: 0) }
        return Footprint(current: Int64(info.phys_footprint), peak: info.ledger_phys_footprint_peak, remaining: info.limit_bytes_remaining)
    }

    static func mib(_ bytes: Int64) -> Int { Int(bytes >> 20) }
}

/// The highest footprint while `work` runs, sampled every 20 ms (the kernel's
/// peak covers the whole launch, not one step).
final class PeakSampler {
    private var peak: Int64 = 0
    private let lock = NSLock()
    private var timer: DispatchSourceTimer?

    func start() {
        peak = Footprint.now().current
        let timer = DispatchSource.makeTimerSource(queue: DispatchQueue(label: "peak-sampler", qos: .utility))
        timer.schedule(deadline: .now(), repeating: .milliseconds(20))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            let now = Footprint.now().current
            self.lock.lock(); self.peak = max(self.peak, now); self.lock.unlock()
        }
        timer.resume()
        self.timer = timer
    }

    func stop() -> Int64 {
        timer?.cancel()
        timer = nil
        let now = Footprint.now().current
        lock.lock(); defer { lock.unlock() }
        return max(peak, now)
    }
}
