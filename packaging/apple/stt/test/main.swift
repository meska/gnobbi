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
check(gnobbi_stt_availability("ja") == 2, "availability(ja) unsupported")
check(gnobbi_stt_availability("xx-invalid") == 2, "availability(garbage) unsupported")

// 3. transcribe with an unserved language, and with a locale the environment cannot serve.
let flag: UInt8 = 0
var flag2: UInt8 = 0
let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int) -> Void = { _, _, _ in }
let fr = samples.withUnsafeBufferPointer { gnobbi_stt_transcribe($0.baseAddress, $0.count, 16_000, "ja", nil, cb, nil) }
check(fr == 1, "transcribe(ja) = unsupported")
withUnsafePointer(to: flag) { p in
    let r = samples.withUnsafeBufferPointer { gnobbi_stt_transcribe($0.baseAddress, $0.count, 16_000, "it", p, cb, nil) }
    print("transcribe it =", r)
    check(it == 2 ? r == 1 : true, "unavailable engine answers unsupported")
}
// 4. A NULL cancel flag means "never cancelled"; a set flag still cancels.
var set: UInt8 = 1
check(!cancelled(nil), "NULL cancel is not a cancellation")
check(withUnsafePointer(to: &set) { cancelled($0) } && !withUnsafePointer(to: &flag2) { cancelled($0) }, "cancel byte is read")
let big = samples.withUnsafeBufferPointer { gnobbi_stt_transcribe($0.baseAddress, $0.count, 16_000, "it", nil, cb, nil) }
check(big != 3, "NULL cancel does not abort a transcription")

// 5. No watcher callback runs after the guarded call returns (a slow tick, 300 ms, is in flight when work ends).
actor Ticks { var running = false; var after = 0; var done = false; var n = 0
    func start() { running = true; n += 1 }
    func end() { running = false }
    func finish() { done = true }
    func late() { if done { after += 1 } }
    func state() -> (Bool, Int, Int) { (running, n, after) } }
let ticks = Ticks()
_ = try await withWatcher(every: .milliseconds(10), poll: {
    await ticks.start(); await ticks.late()
    usleep(300_000) // a synchronous C-style callback: cancellation cannot cut it short
    await ticks.late(); await ticks.end(); return false
}) { try await Task.sleep(for: .milliseconds(100)) }
await ticks.finish()
try await Task.sleep(for: .milliseconds(500))
let (stillRunning, n, after) = await ticks.state()
check(!stillRunning && n >= 1 && after == 0, "watcher finished before withWatcher returned")
exit(failed ? 1 : 0)
