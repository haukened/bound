import Foundation

/// Keeps count of wrong typed codes in the settings, so that closing Bound doesn't start it again. The core
/// decides what it means.
final class WrongCodes: WrongCodeCount {
    static let setting = "wrongCodes" + (profile.map { "-\($0)" } ?? "")

    func kept() -> Data { Lifetime.settings?.data(forKey: Self.setting) ?? Data() }

    func keep(count: Data) {
        Lifetime.settings?.set(count.isEmpty ? nil : count, forKey: Self.setting)
        // The core looks at an answer only after it's counted, so this can't wait.
        Lifetime.settings?.synchronize()
    }

    func uptime() -> Uptime { Uptime(restart: restartMark, seconds: clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) / NSEC_PER_SEC) }
}

#if os(iOS)
/// Another text after each restart. iOS doesn't let apps read `kern.bootsessionuuid`, so this is a random
/// number in memory that belongs to the app group. It stays when Bound is closed and goes when the iPhone
/// restarts. Empty if there's no such memory. Then only the clocks tell a restart, and somebody who restarts
/// may have to wait for up to an hour after it.
let restartMark: String = {
    var bytes = [UInt8](repeating: 0, count: 16)
    let size = bytes.count
    let file = openSharedMemory(appGroup + "/restart")
    guard file >= 0 else { return "" }
    defer { close(file) }
    // Only a new one takes a size, and it's all zeros.
    ftruncate(file, off_t(size))
    guard let memory = mmap(nil, size, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0), memory != MAP_FAILED else { return "" }
    defer { munmap(memory, size) }
    memcpy(&bytes, memory, size)
    if bytes.allSatisfy({ $0 == 0 }) {
        for place in bytes.indices { bytes[place] = .random(in: 0...255) }
        memcpy(memory, bytes, size)
    }
    return Data(bytes).base64EncodedString()
}()
#else
/// Another text after each restart. Empty if macOS doesn't say.
let restartMark: String = {
    var text = [CChar](repeating: 0, count: 64), size = text.count
    guard sysctlbyname("kern.bootsessionuuid", &text, &size, nil, 0) == 0 else { return "" }
    return String(cString: text)
}()
#endif
