import Foundation
import UniformTypeIdentifiers

extension Outbox {
    func importItem(_ provider: NSItemProvider) async throws -> String? {
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        let isFile = types.contains(where: { $0.conforms(to: .fileURL) })
        if !isFile && provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
            if let url = try await provider.loadItem(forTypeIdentifier: UTType.url.identifier) as? URL,
               !url.isFileURL { return url.absoluteString }
        }
        if !isFile && provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
           let value = try await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) as? String {
            return value
        }
        guard let type = types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) else {
            // Some Files providers offer only a security-scoped URL. Never open
            // an arbitrary file URL supplied as text by a host app.
            guard isFile,
                  let url = try await provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier) as? URL,
                  url.isFileURL, url.startAccessingSecurityScopedResource() else {
                throw Problem(localized("Couldn’t read this file. Try sharing it from Files."))
            }
            defer { url.stopAccessingSecurityScopedResource() }
            try copy(url)
            return nil
        }
        let name = provider.suggestedName
        // The temporary URL is valid only for the lifetime of the callback.
        try await withCheckedThrowingContinuation { (result: CheckedContinuation<Void, Error>) in
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                do {
                    guard let url else { throw error ?? Problem(localized("Couldn’t read this file.")) }
                    try self.copy(url, name: name)
                    result.resume()
                } catch { result.resume(throwing: error) }
            }
        }
        return nil
    }
}
