import Foundation

/// The film engine in this process (crates/spektrafilm-ffi): the helper's
/// JSON-lines protocol as function calls. Calls run one at a time on `queue`.
final class Engine {
    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private let handle: OpaquePointer
    private let queue = DispatchQueue(label: "engine", qos: .userInitiated)
    private var nextID: UInt64 = 1

    init(dataDirectory: URL) throws {
        guard let handle = negs_engine_open(dataDirectory.path) else {
            throw Failure(message: "The engine couldn't open its data at \(dataDirectory.path).")
        }
        self.handle = handle
    }

    deinit { negs_engine_close(handle) }

    /// Sends `command` with `fields`; `progress` gets each update (on the
    /// engine's queue) before the result arrives.
    func call(_ command: String, _ fields: [String: Any] = [:],
              progress: ((_ stage: String, _ done: Int, _ total: Int) -> Void)? = nil) async throws -> [String: Any] {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { [self] in
                do { continuation.resume(returning: try callNow(command, fields, progress: progress)) }
                catch { continuation.resume(throwing: error) }
            }
        }
    }

    func releaseCaches() {
        queue.async { [handle] in negs_engine_release_caches(handle) }
    }

    /// `releaseCaches`, returning once the engine has let go.
    func releaseCachesNow() async {
        await withCheckedContinuation { continuation in
            queue.async { [handle] in
                negs_engine_release_caches(handle)
                continuation.resume()
            }
        }
    }

    private final class Lines { var items: [Data] = [] }

    private func callNow(_ command: String, _ fields: [String: Any],
                         progress: ((String, Int, Int) -> Void)?) throws -> [String: Any] {
        var request = fields
        request["command"] = command
        request["id"] = nextID
        nextID += 1
        let json = try JSONSerialization.data(withJSONObject: request)
        let lines = Lines()
        json.withUnsafeBytes { bytes in
            negs_engine_call(handle, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, { context, line, length in
                guard let context, let line else { return }
                Unmanaged<Lines>.fromOpaque(context).takeUnretainedValue().items.append(Data(bytes: line, count: length))
            }, Unmanaged.passUnretained(lines).toOpaque())
        }
        for line in lines.items {
            guard let message = try JSONSerialization.jsonObject(with: line) as? [String: Any] else { continue }
            if let update = message["progress"] as? [String: Any] {
                progress?(update["stage"] as? String ?? "", update["done"] as? Int ?? 0, update["total"] as? Int ?? 0)
            } else if let error = message["error"] as? String {
                throw Failure(message: error)
            } else if let result = message["result"] as? [String: Any] {
                return result
            }
        }
        throw Failure(message: "The engine gave no answer to \(command).")
    }
}
