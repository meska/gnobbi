// A voice note longer than the analyzer's input window (compiled with gnobbi_stt.swift by long.sh).
// Synthetic speech only; the transcript is never printed.
import Foundation

let pcm = try! Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])).withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
guard gnobbi_stt_availability("it-IT") == 0 else { print("SKIP it-IT speech asset not available"); exit(2) }

final class Heard { var text = "" }
let heard = Heard()
let code = pcm.withUnsafeBufferPointer { samples in
    gnobbi_stt_transcribe(samples.baseAddress, samples.count, 16_000, "it-IT", nil, { ctx, utf8, len in
        Unmanaged<Heard>.fromOpaque(ctx!).takeUnretainedValue().text += String(decoding: UnsafeBufferPointer(start: utf8, count: len), as: UTF8.self)
    }, Unmanaged.passUnretained(heard).toOpaque())
}
// Only the opening words say «girasole»: they are what the analyzer lost.
let ok = code == 0 && heard.text.lowercased().contains("girasol")
print(ok ? "ok" : "FAIL", "opening words of a \(pcm.count / 16_000) s note: code \(code), \(heard.text.count) characters")
exit(ok ? 0 : 1)
