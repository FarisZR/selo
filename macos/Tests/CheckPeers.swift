import Foundation
import Security

@main
enum CheckPeers {
    static func matches(_ url: URL, _ text: String) -> Bool {
        var code: SecStaticCode?
        var requirement: SecRequirement?
        guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
              SecRequirementCreateWithString(text as CFString, [], &requirement) == errSecSuccess,
              let requirement else { fatalError("Cannot check \(url.path) against \(text)") }
        return SecStaticCodeCheckValidity(code, [], requirement) == errSecSuccess
    }

    static func main() {
        let app = URL(fileURLWithPath: CommandLine.arguments[1]).standardizedFileURL
        let cli = app.appending(path: "Contents/Helpers/selo")
        let agent = app.appending(path: "Contents/Helpers/selo-agent")
        let clients = clientRequirement(in: app)
        let service = agentRequirement(in: app)
        precondition(matches(app, clients) && matches(cli, clients) && matches(agent, service))
        precondition(!matches(agent, clients) && !matches(cli, service))
        if signingRequirement.isEmpty {
            precondition(clients.contains("cdhash") && service.contains("cdhash"))
            precondition(!matches(agent, agentRequirement(in: app.deletingLastPathComponent())))
        }
    }
}
