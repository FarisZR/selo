import AVFoundation
import CoreImage
import SwiftUI

struct LinkPanel: View {
    @ObservedObject var client: Client
    let pairing: Bool
    @State private var link: String
    @State private var files: [URL]
    @State private var text: String
    @State private var showCode: Bool
    @State private var scanning = false
    @State private var wrongCode = false
    @State private var busy = false

    init(client: Client, pairing: Bool, link: String, files: [URL] = [], text: String = "") {
        self.client = client
        self.pairing = pairing
        _link = State(initialValue: link)
        _files = State(initialValue: files)
        _text = State(initialValue: text)
        _showCode = State(initialValue: link.isEmpty && files.isEmpty && text.isEmpty)
    }

    var body: some View {
        VStack(spacing: 18) {
            Text(pairing ? localized("Add device") : localized("One-time transfer")).font(.title2.bold())
            let show = Text(pairing ? localized("Show code") : localized("Receive")).tag(true)
            let use = Text(pairing ? localized("Use a code") : localized("Send")).tag(false)
            Picker("Method", selection: $showCode) {
                if SeloApp.reverseControls {
                    use
                    show
                } else {
                    show
                    use
                }
            }.pickerStyle(.segmented).labelsHidden().disabled(busy)
            if showCode {
                Invitation(client: client, pairing: pairing)
            } else {
                HStack {
                    TextField(pairing ? localized("Paste pairing link") : localized("Paste one-time link"), text: $link)
                        .textFieldStyle(.roundedBorder)
                    Button { scanning.toggle() } label: {
                        Label(scanning ? localized("Stop") : localized("Scan"), systemImage: "camera")
                    }
                }
                if scanning {
                    Scanner { result in
                        scanning = false
                        switch result {
                        case .success(let code):
                            link = code
                            wrongCode = mismatched(code)
                        case .failure(let error): client.error(error.localizedDescription)
                        }
                    }.frame(width: 300, height: 200).clipShape(.rect(cornerRadius: 12))
                } else if pairing {
                    Text("Only pair with your own devices. They join your network and can send files without asking.")
                        .multilineTextAlignment(.center).foregroundStyle(.secondary)
                } else {
                    if files.isEmpty {
                        TextDraft(text: $text)
                        Button("Choose files instead…") { if let urls = pickFiles() { files = urls } }
                    } else {
                        FileSummary(files: files)
                        Button("Remove files") { files = [] }
                    }
                }
            }
            HStack {
                Button("Close") { client.panel = nil }.keyboardShortcut(.cancelAction).disabled(busy)
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                if !showCode {
                    Button(pairing ? localized("Pair") : localized("Send"), action: submit)
                        .keyboardShortcut(.defaultAction)
                        .disabled(scanning || busy || link.isEmpty || (!pairing && files.isEmpty && text.isEmpty))
                }
            }
        }
        .padding(24).frame(width: 408)
        .alert(pairing ? localized("This is a one-time transfer code. Switch to Send?")
                       : localized("This is a pairing code. Ask for a one-time transfer code to send without pairing."),
               isPresented: $wrongCode) {
            if pairing {
                Button("One-time transfer") { client.panel = .once(link.trimmingCharacters(in: .whitespacesAndNewlines)) }
                Button("Cancel", role: .cancel) { link = "" }
            } else {
                Button("OK") { link = "" }
            }
        }
    }

    private func mismatched(_ code: String) -> Bool {
        code.hasPrefix(pairing ? "selo://receive/" : "selo://pair/")
    }

    private func submit() {
        let code = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !mismatched(code) else { wrongCode = true; return }
        busy = true
        if pairing {
            client.run({ try $0.perform(.pair(code)) }, then: { _ in client.panel = nil }, failed: { busy = false })
        } else {
            client.send(files, text: text, to: [], once: code, failed: { busy = false })
        }
    }
}

struct Invitation: View {
    @ObservedObject var client: Client
    let pairing: Bool
    @State private var code: ReceiveCode?
    @State private var image: NSImage?
    @State private var copied = false
    @State private var expired = false
    @State private var generation: UUID?

    var body: some View {
        VStack(spacing: 14) {
            Group {
                if let image {
                    Image(nsImage: image).interpolation(.none).resizable()
                        .padding(16).background(.white, in: .rect(cornerRadius: 14))
                        .accessibilityLabel(pairing ? localized("Pairing code") : localized("One-time code"))
                } else if expired {
                    Text("Code expired")
                } else {
                    ProgressView()
                }
            }.frame(width: 236, height: 236)
            Text(pairing
                 ? localized("Scan with Selo on a device you trust. It will join your network and can send files without asking.")
                 : localized("Anyone with this code can send one transfer. Keep this window open. The code expires in 10 minutes."))
                .foregroundStyle(.secondary).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button {
                    if let code { client.copy(code.link); copied = true }
                } label: {
                    Label(copied ? localized("Copied") : localized("Copy link"), systemImage: copied ? "checkmark" : "link")
                }.disabled(code == nil)
                Button("New code") { stop(); start() }.disabled(code == nil && !expired)
            }
        }
        .onAppear(perform: start)
        .onDisappear(perform: stop)
        .onChange(of: client.transfers.first?.id) {
            if !pairing, let code, client.transfers.contains(where: { $0.id == code.id }) { client.panel = nil }
        }
        .task(id: code?.id) {
            guard !pairing, code != nil else { return }
            do { try await Task.sleep(for: .seconds(600)) } catch { return }
            stop()
            expired = true
        }
    }

    private func start() {
        expired = false
        copied = false
        let token = UUID()
        generation = token
        #if SCREENSHOTS
        display(ReceiveCode(link: "selo://pair/invalid-example-" + String(repeating: "demo", count: 32), id: "preview"))
        return
        #else
        client.run({ engine in
            try engine.call(pairing ? .startPairing : .receive, as: ReceiveCode.self)
        }, then: { result in
            // Closing the window can race the first address lookup.
            guard generation == token else {
                if !pairing { client.run { try $0.perform(.stopReceiving(result.id)) } }
                return
            }
            display(result)
        }, failed: { expired = true })
        #endif
    }

    private func display(_ value: ReceiveCode) {
        code = value
        let filter = CIFilter(name: "CIQRCodeGenerator", parameters: [
            "inputMessage": Data(value.link.utf8), "inputCorrectionLevel": "M"
        ])
        if let output = filter?.outputImage?.transformed(by: CGAffineTransform(scaleX: 8, y: 8)),
           let cg = CIContext().createCGImage(output, from: output.extent) {
            image = NSImage(cgImage: cg, size: output.extent.size)
        }
    }

    private func stop() {
        generation = nil
        if pairing { client.run { try $0.perform(.stopPairing) } }
        else if let code { client.run { try $0.perform(.stopReceiving(code.id)) } }
        code = nil
        image = nil
    }
}

private struct Scanner: NSViewRepresentable {
    let result: (Result<String, Error>) -> Void

    func makeCoordinator() -> Camera { Camera(result: result) }

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        view.wantsLayer = true
        let camera = context.coordinator
        let layer = AVCaptureVideoPreviewLayer(session: camera.session)
        layer.videoGravity = .resizeAspectFill
        view.layer = layer
        camera.start()
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}

    static func dismantleNSView(_ view: NSView, coordinator: Camera) {
        coordinator.stop()
    }

    final class Camera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
        let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "Selo.camera")
        private let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil,
                                          options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        private var active = true
        private let result: (Result<String, Error>) -> Void

        init(result: @escaping (Result<String, Error>) -> Void) { self.result = result }

        func start() {
            AVCaptureDevice.requestAccess(for: .video) { [weak self] granted in
                guard let self else { return }
                self.queue.async {
                    guard self.active else { return }
                    let output = AVCaptureVideoDataOutput()
                    guard granted, let camera = AVCaptureDevice.default(for: .video),
                          let input = try? AVCaptureDeviceInput(device: camera),
                          self.session.canAddInput(input), self.session.canAddOutput(output) else {
                        self.finish(.failure(NSError(domain: "Selo", code: 1, userInfo: [
                            NSLocalizedDescriptionKey: localized("Camera unavailable. Check camera access in System Settings or paste a link.")
                        ])))
                        return
                    }
                    output.alwaysDiscardsLateVideoFrames = true
                    output.setSampleBufferDelegate(self, queue: self.queue)
                    self.session.addInput(input)
                    self.session.addOutput(output)
                    self.session.startRunning()
                }
            }
        }

        func captureOutput(_ output: AVCaptureOutput, didOutput frame: CMSampleBuffer, from connection: AVCaptureConnection) {
            guard active, let buffer = CMSampleBufferGetImageBuffer(frame),
                  let qr = detector?.features(in: CIImage(cvPixelBuffer: buffer)).first as? CIQRCodeFeature,
                  let link = qr.messageString, link.hasPrefix("selo://") else { return }
            finish(.success(link))
        }

        private func finish(_ value: Result<String, Error>) {
            active = false
            DispatchQueue.main.async { self.result(value) }
        }

        func stop() {
            queue.async {
                self.active = false
                self.session.stopRunning()
            }
        }
    }
}
