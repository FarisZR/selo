import Foundation
import Security

private let appID = "io.github.fariszr.Selo"
let serviceName = appID + ".agent"
let appURL = (Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0]))
    .resolvingSymlinksInPath().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

func agentRequirement(in app: URL = appURL) -> String {
    requirement(serviceName, at: app.appending(path: "Contents/Helpers/selo-agent"))
}

func clientRequirement(in app: URL = appURL) -> String {
    let gui = requirement(appID, at: app)
    let cli = requirement(appID + ".cli", at: app.appending(path: "Contents/Helpers/selo"))
    return "(\(gui)) or (\(cli))"
}

private func requirement(_ id: String, at url: URL) -> String {
    let identifier = "identifier \"\(id)\""
    if !signingRequirement.isEmpty { return signingRequirement + identifier }

    // Anyone can claim an identifier. An ad hoc signature pins this exact bundled build.
    var code: SecStaticCode?
    var requirement: SecRequirement?
    var text: CFString?
    guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess, let code,
          SecCodeCopyDesignatedRequirement(code, [], &requirement) == errSecSuccess, let requirement,
          SecRequirementCopyString(requirement, [], &text) == errSecSuccess, let text else {
        return "never"
    }
    return "\(identifier) and (\(text))"
}
