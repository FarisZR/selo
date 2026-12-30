#if SELO_CRASH_REPORTS
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

enum CrashEnvelope {
    case ios, macos

    private var dsn: String {
        switch self {
        case .ios: return "https://a2c1f431ac299b3fe1c7291a3d54b55d@o4511192693014528.ingest.de.sentry.io/4512687544205392"
        case .macos: return "https://fa60b6cebce744e7a3cc29087d01460a@o4511192693014528.ingest.de.sentry.io/4512687544205395"
        }
    }

    private struct Diagnostic: Decodable {
        let callStackTree: Tree
    }

    private struct Tree: Decodable {
        let callStacks: [Stack]
        struct Stack: Decodable {
            let threadAttributed: Bool?
            let callStackRootFrames: [Frame]
        }
        struct Frame: Decodable {
            let binaryName: String?
            let binaryUUID: UUID?
            let address: UInt64?
            let offsetIntoBinaryTextSegment: UInt64?
            let subFrames: [Frame]?
        }
    }

    // https://develop.sentry.dev/sdk/data-model/envelopes/
    func request(version: String, exception: Int?, stack: Data) -> URLRequest? {
        let app = self == .ios ? "selo-ios" : "selo-macos"
        guard version.range(of: #"\A[0-9]{1,10}(?:\.[0-9]{1,10}\.[0-9]{1,10})?\z"#, options: .regularExpression) != nil,
              var endpoint = URLComponents(string: dsn) else { return nil }
        endpoint.user = nil
        endpoint.path = "/api" + endpoint.path + "/envelope/"
        guard let url = endpoint.url else { return nil }
        let types = [1: "EXC_BAD_ACCESS", 2: "EXC_BAD_INSTRUCTION", 3: "EXC_ARITHMETIC",
                     6: "EXC_BREAKPOINT", 10: "EXC_CRASH", 11: "EXC_RESOURCE", 12: "EXC_GUARD"]
        var error: [String: Any] = ["type": types[exception ?? 0] ?? "Native crash",
                                    "mechanism": ["type": "metrickit", "handled": false]]
        var frames: [[String: Any]] = []
        var images: [UUID: [String: String]] = [:]
        let decoder = JSONDecoder()
        let tree = (try? decoder.decode(Tree.self, from: stack))
            ?? (try? decoder.decode(Diagnostic.self, from: stack).callStackTree)
        let thread = tree?.callStacks.first { $0.threadAttributed == true }
        var next = thread?.callStackRootFrames.first
        while let frame = next {
            next = frame.subFrames?.first
            guard let name = frame.binaryName, ["Selo", "selo-agent", "selo", "libselo_ffi.dylib"].contains(name),
                  let id = frame.binaryUUID, let ip = frame.address,
                  let offset = frame.offsetIntoBinaryTextSegment, offset < ip else { continue }
            let base = "0x" + String(ip - offset, radix: 16)
            images[id] = ["type": "macho", "debug_id": id.uuidString, "image_addr": base]
            frames.append(["instruction_addr": "0x" + String(ip, radix: 16), "image_addr": base, "in_app": true])
        }
        // MetricKit starts at the crashing frame. Sentry starts at the caller.
        if !frames.isEmpty { error["stacktrace"] = ["frames": Array(frames.reversed())] }
        let id = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let event: [String: Any] = [
            "event_id": id, "level": "fatal", "platform": "cocoa", "environment": "production",
            "release": "\(app)@\(version)", "exception": ["values": [error]],
            "debug_meta": ["images": Array(images.values)]
        ]
        let header = ["event_id": id, "dsn": dsn, "sent_at": ISO8601DateFormatter().string(from: Date())]
        guard var body = try? JSONSerialization.data(withJSONObject: header),
              let data = try? JSONSerialization.data(withJSONObject: event) else { return nil }
        body.append(Data("\n{\"type\":\"event\",\"length\":\(data.count)}\n".utf8))
        body.append(data)
        body.append(10)
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/x-sentry-envelope", forHTTPHeaderField: "Content-Type")
        request.httpBody = body
        return request
    }
}
#endif
