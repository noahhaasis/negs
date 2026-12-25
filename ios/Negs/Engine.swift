import Foundation
import os

/// The film engine in this process (crates/spektrafilm-ffi): the helper's
/// JSON-lines protocol as function calls. One request runs at a time, as the
/// engine works; waiting `urgent` requests (the photograph's renders, export)
/// go before waiting background ones (stock previews), as Android's Engine does.
final class Engine: @unchecked Sendable {
    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    typealias Progress = @Sendable (_ stage: String, _ done: Int, _ total: Int) -> Void

    private let handle: OpaquePointer
    private let thread = DispatchQueue(label: "engine", qos: .userInitiated)
    private let lock = NSLock()
    private var scheduler = Scheduler()
    private var nextID: UInt64 = 1

    private struct Job {
        let run: () -> Void
    }

    private struct Scheduler {
        var urgent: [Job] = []
        var background: [Job] = []
        var running = false

        mutating func next() -> Job? {
            if !urgent.isEmpty { return urgent.removeFirst() }
            if !background.isEmpty { return background.removeFirst() }
            return nil
        }
    }

    init(dataDirectory: URL) throws {
        guard let handle = negs_engine_open(dataDirectory.path) else {
            throw Failure(message: "The engine couldn't open its data at \(dataDirectory.path).")
        }
        self.handle = handle
    }

    deinit { negs_engine_close(handle) }

    /// Sends `command` with `fields`; `progress` gets each update, on the
    /// engine's thread, while the request runs.
    func call(_ command: String, _ fields: [String: JSON] = [:], urgent: Bool = true,
              progress: Progress? = nil) async throws -> JSON {
        try await withCheckedThrowingContinuation { continuation in
            enqueue(urgent: urgent) { [self] in
                do { continuation.resume(returning: try callNow(command, fields, progress: progress)) }
                catch { continuation.resume(throwing: error) }
            }
        }
    }

    /// For the measurement spike: JSONSerialization's values in and out.
    func callAny(_ command: String, _ fields: [String: Any] = [:]) async throws -> [String: Any] {
        let result = try await call(command, fields.mapValues { JSON(foundation: $0) })
        return result.plain as? [String: Any] ?? [:]
    }

    /// Drops every cache, once the requests before it have run.
    func releaseCaches() async {
        await withCheckedContinuation { continuation in
            enqueue(urgent: false) { [handle] in
                negs_engine_release_caches(handle)
                continuation.resume()
            }
        }
    }

    private func enqueue(urgent: Bool, _ run: @escaping () -> Void) {
        let start = lock.withLock { () -> Bool in
            if urgent { scheduler.urgent.append(Job(run: run)) } else { scheduler.background.append(Job(run: run)) }
            if scheduler.running { return false }
            scheduler.running = true
            return true
        }
        if start { thread.async { [self] in drain() } }
    }

    private func drain() {
        while let job = lock.withLock({ () -> Job? in
            let job = scheduler.next()
            if job == nil { scheduler.running = false }
            return job
        }) {
            job.run()
        }
    }

    private final class Lines {
        var items: [Data] = []
        let progress: Progress?
        init(progress: Progress?) { self.progress = progress }
    }

    private func callNow(_ command: String, _ fields: [String: JSON], progress: Progress?) throws -> JSON {
        var request = fields
        request["command"] = .string(command)
        request["id"] = .number(Double(nextID))
        nextID += 1
        let json = try JSONSerialization.data(withJSONObject: JSON.object(request).plain)
        let lines = Lines(progress: progress)
        json.withUnsafeBytes { bytes in
            negs_engine_call(handle, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, { context, line, length in
                guard let context, let line else { return }
                let lines = Unmanaged<Lines>.fromOpaque(context).takeUnretainedValue()
                let data = Data(bytes: line, count: length)
                // Progress as it comes, so an export's bar moves.
                if let progress = lines.progress,
                   let message = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   let update = message["progress"] as? [String: Any] {
                    progress(update["stage"] as? String ?? "", update["done"] as? Int ?? 0, update["total"] as? Int ?? 0)
                    return
                }
                lines.items.append(data)
            }, Unmanaged.passUnretained(lines).toOpaque())
        }
        for line in lines.items {
            let message = JSON(foundation: try JSONSerialization.jsonObject(with: line))
            if message["progress"] != nil { continue }
            if let error = message["error"]?.text { throw Failure(message: error) }
            if let result = message["result"] { return result }
        }
        throw Failure(message: "The engine gave no answer to \(command).")
    }
}
