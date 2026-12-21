// Environment probe (compiled together with gnobbi_stt.swift, run in the VM / simulator).
// Exit 0 = every check held. Uses only synthetic silence; prints no transcript.
import AVFoundation
import Foundation

var failed = false
func check(_ ok: Bool, _ what: String) { print(ok ? "ok" : "FAIL", what); if !ok { failed = true } }

// 1. The input buffer is built in memory from a raw pointer.
let samples = [Float](repeating: 0, count: 16_000)
let buffer = samples.withUnsafeBufferPointer { makeBuffer($0.baseAddress!, $0.count, 16_000) }
check(buffer?.frameLength == 16_000 && buffer?.format.sampleRate == 16_000 && buffer?.format.channelCount == 1, "in-memory AVAudioPCMBuffer 16k mono")
check(makeBuffer(samples, 0, 16_000) == nil, "empty pcm rejected")

// 2. availability never crashes; unsupported languages are always unsupported.
let it = gnobbi_stt_availability("it")
print("availability it =", it)
check((0...2).contains(it), "availability(it) in range")
check(gnobbi_stt_availability("fr") == 2, "availability(fr) unsupported")
check(gnobbi_stt_availability("xx-invalid") == 2, "availability(garbage) unsupported")

// 3. transcribe with an unserved language, and with a locale the environment cannot serve.
let flag: UInt8 = 0
let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int) -> Void = { _, _, _ in }
let fr = samples.withUnsafeBufferPointer { gnobbi_stt_transcribe($0.baseAddress, $0.count, 16_000, "fr", nil, cb, nil) }
check(fr == 1, "transcribe(fr) = unsupported")
withUnsafePointer(to: flag) { p in
    let r = samples.withUnsafeBufferPointer { gnobbi_stt_transcribe($0.baseAddress, $0.count, 16_000, "it", p, cb, nil) }
    print("transcribe it =", r)
    check(it == 2 ? r == 1 : true, "unavailable engine answers unsupported")
}
exit(failed ? 1 : 0)
