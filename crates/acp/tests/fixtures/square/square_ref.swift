// Apple's QR encoder and decoder, a reference that did not come from Yi. Build it with
// `swiftc -O square_ref.swift -o square_ref` on a Mac, then:
//   square_ref fixture            writes reference.json: CoreImage's matrix for each case below
//   square_ref decode <image>...  each image's payloads as Vision, the iPhone Camera's reader, finds them
import CoreImage
import Foundation
import ImageIO
import Vision

// Lower case keeps CoreImage in byte mode, the one mode Yi's encoder writes. The lengths sit at
// version 1's limit and one past it, a host's link, version 7's version blocks, and the limits of
// versions 3, 5, 6, 8, 9 and 10.
let cases: [String] = {
    let filler = String(repeating: "abcdefghjkmnpqrstvwxyz?=&.-", count: 12)
    let cut = { (n: Int) in String(("yi://pair/" + filler).prefix(n)) }
    return [cut(17), cut(18),
            "yi://pair/7k4m2p9qrstvwxyz5h3j8n6b1c?relay=relay.example.invalid:7421&host=forge",
            cut(140), cut(53), cut(106), cut(134), cut(192), cut(230), cut(271)]
}()

func matrix(_ text: String) -> [String] {
    let filter = CIFilter(name: "CIQRCodeGenerator")!
    filter.setValue(text.data(using: .utf8), forKey: "inputMessage")
    filter.setValue("L", forKey: "inputCorrectionLevel")
    let image = filter.outputImage!
    let extent = image.extent
    let width = Int(extent.width), height = Int(extent.height)
    var pixels = [UInt8](repeating: 0, count: width * height * 4)
    CIContext().render(image, toBitmap: &pixels, rowBytes: width * 4, bounds: extent,
                       format: .RGBA8, colorSpace: CGColorSpaceCreateDeviceRGB())
    // CoreImage's image carries a one-module light margin, which the matrix drops.
    return (1..<(height - 1)).map { y in
        String((1..<(width - 1)).map { x in pixels[(y * width + x) * 4] < 128 ? "1" : "0" })
    }
}

func decode(_ path: String) {
    let url = URL(fileURLWithPath: path) as CFURL
    guard let source = CGImageSourceCreateWithURL(url, nil),
          let image = CGImageSourceCreateImageAtIndex(source, max(CGImageSourceGetCount(source) - 1, 0), nil)
    else { print("\(path)\tunreadable"); return }
    let request = VNDetectBarcodesRequest()
    request.symbologies = [.qr]
    try? VNImageRequestHandler(cgImage: image).perform([request])
    let found = (request.results ?? []).compactMap { $0.payloadStringValue }
    print("\(path)\t\(found.isEmpty ? "NONE" : found.joined(separator: " | "))")
}

let args = CommandLine.arguments
if args.count == 2 && args[1] == "fixture" {
    let doc: [String: Any] = [
        "note": "CoreImage's CIQRCodeGenerator at correction level L, one string a row, 1 dark; written by square_ref.swift",
        "cases": cases.map { ["text": $0, "rows": matrix($0)] },
    ]
    let data = try! JSONSerialization.data(withJSONObject: doc, options: [.prettyPrinted, .sortedKeys])
    try! data.write(to: URL(fileURLWithPath: "reference.json"))
} else if args.count >= 3 && args[1] == "decode" {
    args.dropFirst(2).forEach(decode)
} else {
    print("usage: square_ref fixture | decode <image>..."); exit(2)
}
