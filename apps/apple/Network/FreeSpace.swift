import Foundation

/// How many bytes a file that the owner asked for can take, if the system says.
func freeSpace(at place: URL = .applicationSupportDirectory) -> UInt64? {
    #if DEBUG
    // Lets a test fill the disk.
    if let free = ProcessInfo.processInfo.environment["BOUND_TEST_FREE"].flatMap(UInt64.init) { return free }
    #endif
    let values = try? place.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
    guard let free = values?.volumeAvailableCapacityForImportantUsage, free > 0 else { return nil }
    return UInt64(free)
}
