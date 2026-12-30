import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// Exercise both destinations without subscribing to MetricKit or sending requests.
@main
enum CheckCrashes {
    typealias Object = [String: Any]

    static func main() throws {
        let suite = "Selo.Tests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let preference = CrashPreference(defaults: defaults)
        precondition(preference.accepts(.distantPast))
        preference.setEnabled(false)
        precondition(!CrashPreference(defaults: defaults).accepts(.distantFuture))
        let old = Date(timeIntervalSinceNow: -1)
        preference.setEnabled(true)
        precondition(!preference.accepts(old) && preference.accepts(Date()))

        let id = "13345678-1234-1234-1234-123456789012"
        let stack = """
        {"callStacks":[
          {"threadAttributed":false,"callStackRootFrames":[{"binaryName":"Selo","address":123}]},
          {"threadAttributed":true,"name":"private device","callStackRootFrames":[
            {"binaryName":"Selo","binaryUUID":"\(id)","address":8194,"offsetIntoBinaryTextSegment":2,
             "reason":"private clipboard","subFrames":[
              {"binaryName":"/Users/private/file","binaryUUID":"D5EDBAD0-CAFE-4BAD-9999-000000000001",
               "address":16385,"offsetIntoBinaryTextSegment":1,"subFrames":[
                {"binaryName":"Selo","binaryUUID":"\(id)","address":8193,"offsetIntoBinaryTextSegment":1,
                 "url":"selo://pair/private"}]}]}]}]}
        """
        for target in [CrashEnvelope.ios, .macos] {
            let input = target == .ios ? stack : "{\"callStackTree\":\(stack)}"
            let request = target.request(version: "1.2.3", exception: 1, stack: Data(input.utf8))!
            precondition(request.httpMethod == "POST" && request.url?.user == nil)
            precondition(request.url?.host?.hasSuffix(".ingest.de.sentry.io") == true)
            let project = target == .ios ? "4512687544205392" : "4512687544205395"
            precondition(request.url?.absoluteString.hasSuffix("/api/\(project)/envelope/") == true)
            let data = request.httpBody!
            let text = String(decoding: data, as: UTF8.self)
            precondition(!text.contains("private") && !text.contains("D5EDBAD0"))
            let lines = data.split(separator: 10)
            precondition(lines.count == 3)
            let header = try JSONSerialization.jsonObject(with: lines[0]) as! Object
            let item = try JSONSerialization.jsonObject(with: lines[1]) as! Object
            let event = try JSONSerialization.jsonObject(with: lines[2]) as! Object
            precondition(item["length"] as? Int == lines[2].count && item["type"] as? String == "event")
            precondition(event["event_id"] as? String == header["event_id"] as? String)
            precondition(Set(event.keys) == ["event_id", "platform", "level", "environment", "release", "exception", "debug_meta"])
            precondition(event["release"] as? String == (target == .ios ? "selo-ios@1.2.3" : "selo-macos@1.2.3"))
            let images = (event["debug_meta"] as! Object)["images"] as! [Object]
            precondition(images.count == 1 && images[0]["debug_id"] as? String == id)
            precondition(Set(images[0].keys) == ["type", "debug_id", "image_addr"])
            precondition(images[0]["image_addr"] as? String == "0x2000")
            let error = ((event["exception"] as! Object)["values"] as! [Object])[0]
            precondition(error["type"] as? String == "EXC_BAD_ACCESS")
            let frames = (error["stacktrace"] as! Object)["frames"] as! [Object]
            precondition(frames.map { $0["instruction_addr"] as! String } == ["0x2001", "0x2002"])
            precondition(target.request(version: "42", exception: nil, stack: Data()) != nil)
            precondition(target.request(version: "private", exception: nil, stack: Data()) == nil)
        }
    }
}
