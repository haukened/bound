import Foundation

/// Unpacks a folder in `private` and puts it in `folder`, on the same disk, in one step. The caller notes
/// where it is, and only then deletes `private`. If Bound is stopped before that, calling this again never
/// makes a second one.
func saveFolder(_ file: ArrivedFile, by private: URL, in folder: URL, marking progress: UnpackingProgress? = nil) throws -> SavedFolder {
    if let saved = settlePrivate(private: `private`.path, folder: folder.path) { return saved }
    // The packed one stays until the other is whole.
    let size = try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? UInt64 ?? 0
    if let free = freeSpace(at: folder), free < size { throw BoundError.DiskFull }
    try unpackFolder(path: file.path, name: file.name, private: `private`.path, progress: progress)
    // One by one, thousands of files would take minutes.
    _ = sync_volume_np(`private`.path, SYNC_VOLUME_FULLSYNC | SYNC_VOLUME_WAIT)
    return try leavePrivate(private: `private`.path, folder: folder.path, name: file.name)
}

/// Where a folder is unpacked, by its transfer.
let unpackingPrefix = ".bound-folder-"
func unpackingPlace(of transfer: Data, in folder: URL) -> URL {
    folder.appending(path: unpackingPrefix + transfer.map { String(format: "%02x", $0) }.joined())
}

/// Deletes the private folder that Bound left in `place` when it was stopped. `note` hears where the folder is
/// if it was in `folder` already.
func settleUnpacking(of transfer: Data, in place: URL, for folder: URL, note: (SavedFolder, _ transfer: Data) -> Void) {
    let hidden = unpackingPlace(of: transfer, in: place)
    if let saved = settlePrivate(private: hidden.path, folder: folder.path) { note(saved, transfer) }
    try? FileManager.default.removeItem(at: hidden)
}

/// The same for all that are in `place`, which has to be Bound's own.
func settleUnpacking(in place: URL, for folder: URL, note: (SavedFolder, _ transfer: Data) -> Void) {
    for name in (try? FileManager.default.contentsOfDirectory(atPath: place.path)) ?? [] where name.hasPrefix(unpackingPrefix) {
        let digits = Array(name.dropFirst(unpackingPrefix.count))
        let transfer = Data(stride(from: 0, to: digits.count - 1, by: 2).compactMap { UInt8(String(digits[$0...$0 + 1]), radix: 16) })
        settleUnpacking(of: transfer, in: place, for: folder, note: note)
    }
}
