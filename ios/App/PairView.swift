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
    @State private var image: UIImage?
    @State private var cameraError = false
    @State private var copied = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 22) {
                    Text("Scan this code with Selo on your other device. Keep this screen open until it connects.")
                        .foregroundStyle(.secondary).multilineTextAlignment(.center)
                    Group {
                        if let image {
                            Image(uiImage: image).interpolation(.none).resizable().scaledToFit()
                                .accessibilityLabel("Pairing code for \(client.state.name)")
                        } else { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
                    }
                    .padding(24)
                    .aspectRatio(1, contentMode: .fit)
                    .frame(maxWidth: 290)
                    .background(.white, in: .rect(cornerRadius: 30))
                    .shadow(color: .black.opacity(0.08), radius: 18, y: 8)
                    Button(copied ? "Link copied" : "Copy link", systemImage: copied ? "checkmark" : "link") {
                        if let code = client.code {
                            UIPasteboard.general.setItems([["public.utf8-plain-text": code]],
                                                          options: [.expirationDate: Date().addingTimeInterval(300)])
                            copied = true
                        }
                    }.disabled(client.code == nil)
                    if client.pairing { ProgressView("Pairing") }
                    else {
                        VStack(spacing: 12) {
                            Button { scan() } label: {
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
            .alert("Camera unavailable", isPresented: $cameraError) {
                Button("Paste link") { entering = true }
                Button("Cancel", role: .cancel) {}
            } message: { Text("Allow camera access in Settings or paste a link instead.") }
            .fullScreenCover(isPresented: $scanning) {
                NavigationStack {
                    Scanner { value in
                        scanning = false
                        if let value { client.pair(value) } else { cameraError = true }
                    }
                    .ignoresSafeArea()
                    .navigationTitle("Scan code")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button("Cancel") { scanning = false } }
                }
            }
        }
        .interactiveDismissDisabled(client.pairing)
        .onAppear { if client.code == nil { client.newCode() } }
        .onDisappear { if !scanning { client.endPairing() } }
        .onChange(of: client.code, initial: true) {
            copied = false
            image = client.code.flatMap(Self.qrCode)
        }
    }

    private func scan() {
        Task {
            guard DataScannerViewController.isSupported,
                  await AVCaptureDevice.requestAccess(for: .video),
                  DataScannerViewController.isAvailable else { cameraError = true; return }
            scanning = true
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

private struct Scanner: UIViewControllerRepresentable {
    let result: (String?) -> Void
    func makeCoordinator() -> Coordinator { Coordinator(result: result) }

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
        var result: ((String?) -> Void)?
        init(result: @escaping (String?) -> Void) { self.result = result }
        func dataScanner(_ scanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            for case .barcode(let barcode) in addedItems {
                if let link = barcode.payloadStringValue, link.hasPrefix("selo://pair/") {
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
