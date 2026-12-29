import AVFoundation
import CoreImage.CIFilterBuiltins
import SwiftUI
import VisionKit

struct PairView: View {
    @ObservedObject var client: Client
    @Environment(\.dismiss) private var dismiss
    @State private var scanning = false
    @State private var entering = false
    @State private var link = ""

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 22) {
                    Text("Scan this code with Selo on your other device. Keep this screen open until it connects.")
                        .foregroundStyle(.secondary).multilineTextAlignment(.center)
                    LinkCode(code: client.code, label: localized("Pairing code for {0}", client.state.name), lifetime: 300)
                    if client.pairing { ProgressView("Pairing") }
                    else {
                        VStack(spacing: 12) {
                            Button { scanning = true } label: {
                                Label("Scan code", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
                            }.buttonStyle(.glassProminent)
                            Button { entering = true } label: {
                                Label("Paste link", systemImage: "doc.on.clipboard").frame(maxWidth: .infinity)
                            }.buttonStyle(.glass)
                        }
                        .controlSize(.large)
                    }
                    Label("Pair only your own devices.", systemImage: "lock.fill")
                        .foregroundStyle(.secondary).font(.footnote)
                }
                .frame(maxWidth: 370)
                .padding(24).frame(maxWidth: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("Add device")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) {
                Button("Close", systemImage: "xmark") { dismiss() }.disabled(client.pairing)
            } }
            .alert("Paste pairing link", isPresented: $entering) {
                TextField("selo://pair/…", text: $link)
                    .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                Button("Pair") { client.pair(link) }.disabled(link.isEmpty)
                Button("Cancel", role: .cancel) {}
            }
            .scanLink($scanning, prefix: "selo://pair/", paste: { entering = true }, accept: client.pair)
        }
        .interactiveDismissDisabled(client.pairing)
        .onAppear { if client.code == nil { client.newCode() } }
        .onDisappear { if !scanning { client.endPairing() } }
    }
}

struct LinkCode: View {
    let code: String?
    let label: String
    let lifetime: TimeInterval
    @State private var image: UIImage?
    @State private var copied = false

    var body: some View {
        VStack(spacing: 22) {
            Group {
                if let image {
                    Image(uiImage: image).interpolation(.none).resizable().scaledToFit()
                        .accessibilityLabel(label)
                } else { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            }
            .padding(24)
            .aspectRatio(1, contentMode: .fit)
            .frame(maxWidth: 290)
            .background(.white, in: .rect(cornerRadius: 30))
            .shadow(color: .black.opacity(0.08), radius: 18, y: 8)
            Button(copied ? localized("Link copied") : localized("Copy link"), systemImage: copied ? "checkmark" : "link") {
                if let code {
                    UIPasteboard.general.setItems([["public.utf8-plain-text": code]],
                                                  options: [.expirationDate: Date().addingTimeInterval(lifetime)])
                    copied = true
                }
            }.disabled(code == nil)
        }
        .onChange(of: code, initial: true) {
            copied = false
            image = code.flatMap(Self.qrCode)
        }
    }

    private static func qrCode(_ link: String) -> UIImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(link.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage, let cg = CIContext().createCGImage(output, from: output.extent)
        else { return nil }
        return UIImage(cgImage: cg)
    }
}

extension View {
    func scanLink(_ scanning: Binding<Bool>, prefix: String, paste: @escaping () -> Void,
                  accept: @escaping (String) -> Void) -> some View {
        modifier(LinkScanner(scanning: scanning, prefix: prefix, paste: paste, accept: accept))
    }
}

private struct LinkScanner: ViewModifier {
    @Binding var scanning: Bool
    let prefix: String
    let paste: () -> Void
    let accept: (String) -> Void
    @State private var cameraError = false
    @State private var presenting = false

    func body(content: Content) -> some View {
        content
            .task(id: scanning) {
                guard scanning else { return }
                guard DataScannerViewController.isSupported,
                      await AVCaptureDevice.requestAccess(for: .video),
                      DataScannerViewController.isAvailable else {
                    scanning = false
                    cameraError = true
                    return
                }
                if !Task.isCancelled { presenting = true }
            }
            .alert("Camera unavailable", isPresented: $cameraError) {
                Button("Paste link") { paste() }
                Button("Cancel", role: .cancel) {}
            } message: { Text("Allow camera access in Settings or paste a link instead.") }
            .fullScreenCover(isPresented: $presenting, onDismiss: { scanning = false }) {
                NavigationStack {
                    Scanner(prefix: prefix) { value in
                        presenting = false
                        if let value { accept(value) } else { cameraError = true }
                    }
                    .ignoresSafeArea()
                    .navigationTitle("Scan code")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button("Cancel") { presenting = false } }
                }
            }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let prefix: String
    let result: (String?) -> Void
    func makeCoordinator() -> Coordinator { Coordinator(prefix: prefix, result: result) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
                                                recognizesMultipleItems: false, isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        DispatchQueue.main.async {
            do { try scanner.startScanning() } catch { result(nil) }
        }
        return scanner
    }
    func updateUIViewController(_ controller: DataScannerViewController, context: Context) {}
    static func dismantleUIViewController(_ controller: DataScannerViewController, coordinator: Coordinator) {
        controller.stopScanning()
    }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let prefix: String
        var result: ((String?) -> Void)?
        init(prefix: String, result: @escaping (String?) -> Void) {
            self.prefix = prefix
            self.result = result
        }
        func dataScanner(_ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for case .barcode(let barcode) in addedItems {
                if let link = barcode.payloadStringValue, link.hasPrefix(prefix) {
                    result?(link)
                    result = nil
                    return
                }
            }
        }
        func dataScanner(_ scanner: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            result?(nil)
            result = nil
        }
    }
}
