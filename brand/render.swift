// Turns web pages and SVG files into PNG files, with the fonts and web view of macOS that the app
// uses too: `swift brand/render.swift jobs.json`.
//
// Each job: { "url", "out", "width", "height", "scale"?, "dark"?, "run"? }. A `run` is JavaScript
// that brings the page into the wanted state. It may use `await`.
import AppKit
import WebKit

struct Job: Decodable {
    let url: String
    let out: String
    let width: Double
    let height: Double
    var scale: Double?
    var dark: Bool?
    var run: String?
}

@MainActor
final class Renderer: NSObject, WKNavigationDelegate {
    var loaded: CheckedContinuation<Void, Never>?

    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        loaded?.resume()
        loaded = nil
    }

    func webView(_ view: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        fatalError("cannot load the page: \(error.localizedDescription)")
    }

    func render(_ job: Job) async throws {
        let size = NSRect(x: 0, y: 0, width: job.width, height: job.height)
        let settings = WKWebViewConfiguration()
        settings.websiteDataStore = .nonPersistent()
        settings.preferences.setValue(true, forKey: "allowFileAccessFromFileURLs")
        let view = WKWebView(frame: size, configuration: settings)
        // Off screen, but in a window, or animations would not run.
        let window = NSWindow(contentRect: size, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: job.dark == true ? .darkAqua : .aqua)
        window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000))
        window.contentView = view
        window.orderFrontRegardless()
        view.setValue(false, forKey: "drawsBackground")
        // A web view that thinks nobody can see it stops its animations.
        view.setValue(false, forKey: "windowOcclusionDetectionEnabled")
        view.navigationDelegate = self
        let here = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
        let url = URL(string: job.url, relativeTo: here)!.absoluteURL
        await withCheckedContinuation { waiting in
            loaded = waiting
            if url.isFileURL {
                view.loadFileURL(url, allowingReadAccessTo: here)
            } else {
                view.load(URLRequest(url: url))
            }
        }
        if let run = job.run {
            _ = try await view.callAsyncJavaScript(run, contentWorld: .page)
        }
        try await Task.sleep(for: .milliseconds(150))
        let picture = WKSnapshotConfiguration()
        // Points on this screen, whose own scale counts as well.
        let screen = window.backingScaleFactor
        picture.snapshotWidth = NSNumber(value: job.width * (job.scale ?? 1) / screen)
        let image = try await view.takeSnapshot(configuration: picture)
        let (width, height) = (Int(job.width * (job.scale ?? 1)), Int(job.height * (job.scale ?? 1)))
        let bitmap = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        bitmap.interpolationQuality = .high
        let source = image.cgImage(forProposedRect: nil, context: nil, hints: nil)!
        bitmap.draw(source, in: CGRect(x: 0, y: 0, width: width, height: height))
        let png = NSBitmapImageRep(cgImage: bitmap.makeImage()!).representation(using: .png, properties: [:])!
        try png.write(to: URL(fileURLWithPath: job.out))
        print(job.out, source.width == width ? "" : "(scaled from \(source.width))")
        window.orderOut(nil)
    }
}

let jobs = try JSONDecoder().decode([Job].self, from: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
Task { @MainActor in
    let renderer = Renderer()
    for job in jobs { try await renderer.render(job) }
    exit(0)
}
app.run()
