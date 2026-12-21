// Swift side of gnobbi_stt.h. Everything from the Speech module sits behind
// #available(26) and is compiled with an older deployment target, so its symbols are
// weak and the app still starts on iOS 17 / macOS 12. No text is ever logged or stored.
import AVFoundation
import Foundation
import Speech

// Languages the backend serves; other locales answer "unsupported".
private let servedLanguages: Set<String> = ["it", "en", "fr", "de", "es"]

private func blocking<T: Sendable>(_ body: @escaping @Sendable () async -> T) -> T {
    let done = DispatchSemaphore(value: 0)
    nonisolated(unsafe) var out: T?
    Task.detached { out = await body(); done.signal() }
    done.wait()
    return out!
}

private func locale(_ tag: UnsafePointer<CChar>?) -> Locale {
    guard let tag, tag.pointee != 0 else { return Locale.current }
    return Locale(identifier: String(cString: tag))
}

private func cancelled(_ flag: UnsafePointer<UInt8>?) -> Bool { flag?.pointee != 0 }

/// In-memory mono Float32 buffer: the only way audio reaches the analyzer.
func makeBuffer(_ pcm: UnsafePointer<Float>, _ len: Int, _ rate: Int32) -> AVAudioPCMBuffer? {
    guard len > 0, rate > 0,
          let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: Double(rate), channels: 1, interleaved: false),
          let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(len)),
          let channel = buffer.floatChannelData?[0] else { return nil }
    channel.update(from: pcm, count: len)
    buffer.frameLength = AVAudioFrameCount(len)
    return buffer
}

private func convert(_ input: AVAudioPCMBuffer, to format: AVAudioFormat) -> AVAudioPCMBuffer? {
    if input.format == format { return input }
    guard let converter = AVAudioConverter(from: input.format, to: format) else { return nil }
    let capacity = AVAudioFrameCount(Double(input.frameLength) * format.sampleRate / input.format.sampleRate) + 1024
    guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return nil }
    nonisolated(unsafe) var fed = false
    var error: NSError?
    let status = converter.convert(to: output, error: &error) { _, inputStatus in
        if fed { inputStatus.pointee = .endOfStream; return nil }
        fed = true
        inputStatus.pointee = .haveData
        return input
    }
    return status == .error ? nil : output
}

@available(macOS 26.0, iOS 26.0, *)
private func resolve(_ wanted: Locale) async -> Locale? {
    guard SpeechTranscriber.isAvailable,
          let language = wanted.language.languageCode?.identifier, servedLanguages.contains(language) else { return nil }
    return await SpeechTranscriber.supportedLocale(equivalentTo: wanted)
}

@available(macOS 26.0, iOS 26.0, *)
private func availability26(_ wanted: Locale) async -> Int32 {
    guard let found = await resolve(wanted) else { return 2 }
    let installed = await SpeechTranscriber.installedLocales
    return installed.contains { $0.identifier(.bcp47) == found.identifier(.bcp47) } ? 0 : 1
}

@available(macOS 26.0, iOS 26.0, *)
private func install26(_ wanted: Locale, _ cancel: UnsafePointer<UInt8>?, _ progress: (@convention(c) (UnsafeMutableRawPointer?, Double) -> Void)?, _ ctx: UnsafeMutableRawPointer?) async -> Int32 {
    guard let found = await resolve(wanted) else { return 1 }
    let module = SpeechTranscriber(locale: found, preset: .transcription)
    do {
        guard let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) else { return 0 }
        nonisolated(unsafe) let cancel = cancel
        nonisolated(unsafe) let ctx = ctx
        let watcher = Task {
            while !Task.isCancelled {
                if cancelled(cancel) { request.progress.cancel(); return }
                progress?(ctx, request.progress.fractionCompleted)
                try? await Task.sleep(for: .milliseconds(200))
            }
        }
        defer { watcher.cancel() }
        try await request.downloadAndInstall()
        return 0
    } catch {
        return cancelled(cancel) ? 3 : 4
    }
}

@available(macOS 26.0, iOS 26.0, *)
private func transcribe26(_ input: AVAudioPCMBuffer, _ wanted: Locale, _ cancel: UnsafePointer<UInt8>?, _ onText: @escaping @Sendable (String) -> Void) async -> Int32 {
    guard let found = await resolve(wanted) else { return 1 }
    guard await availability26(wanted) == 0 else { return 2 }
    let module = SpeechTranscriber(locale: found, preset: .transcription)
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]),
          let buffer = convert(input, to: format) else { return 4 }
    let analyzer = SpeechAnalyzer(modules: [module])
    let (stream, feed) = AsyncStream<AnalyzerInput>.makeStream()
    let collector = Task { () -> Bool in
        do {
            for try await result in module.results where result.isFinal { onText(String(result.text.characters)) }
            return true
        } catch { return false }
    }
    nonisolated(unsafe) let cancel = cancel
    let watcher = Task {
        while !Task.isCancelled {
            if cancelled(cancel) { feed.finish(); await analyzer.cancelAndFinishNow(); return }
            try? await Task.sleep(for: .milliseconds(100))
        }
    }
    defer { watcher.cancel() }
    do {
        try await analyzer.start(inputSequence: stream)
        feed.yield(AnalyzerInput(buffer: buffer))
        feed.finish()
        try await analyzer.finalizeAndFinishThroughEndOfInput()
    } catch {
        _ = await collector.value
        return cancelled(cancel) ? 3 : 4
    }
    let ok = await collector.value
    return cancelled(cancel) ? 3 : (ok ? 0 : 4)
}

@_cdecl("gnobbi_stt_availability")
public func gnobbi_stt_availability(_ tag: UnsafePointer<CChar>?) -> Int32 {
    guard #available(macOS 26.0, iOS 26.0, *) else { return 2 }
    let wanted = locale(tag)
    return blocking { await availability26(wanted) }
}

@_cdecl("gnobbi_stt_install")
public func gnobbi_stt_install(_ tag: UnsafePointer<CChar>?, _ cancel: UnsafePointer<UInt8>?, _ progress: (@convention(c) (UnsafeMutableRawPointer?, Double) -> Void)?, _ ctx: UnsafeMutableRawPointer?) -> Int32 {
    guard #available(macOS 26.0, iOS 26.0, *) else { return 1 }
    let wanted = locale(tag)
    nonisolated(unsafe) let cancel = cancel
    nonisolated(unsafe) let ctx = ctx
    return blocking { await install26(wanted, cancel, progress, ctx) }
}

@_cdecl("gnobbi_stt_transcribe")
public func gnobbi_stt_transcribe(_ pcm: UnsafePointer<Float>?, _ len: Int, _ rate: Int32, _ tag: UnsafePointer<CChar>?, _ cancel: UnsafePointer<UInt8>?, _ onText: (@convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int) -> Void)?, _ ctx: UnsafeMutableRawPointer?) -> Int32 {
    guard let pcm, let onText, let buffer = makeBuffer(pcm, len, rate) else { return 4 }
    guard #available(macOS 26.0, iOS 26.0, *) else { return 1 }
    let wanted = locale(tag)
    nonisolated(unsafe) let cancel = cancel
    nonisolated(unsafe) let ctx = ctx
    nonisolated(unsafe) let input = buffer
    return blocking {
        await transcribe26(input, wanted, cancel) { text in
            var text = text
            text.withUTF8 { onText(ctx, $0.baseAddress, $0.count) }
        }
    }
}
