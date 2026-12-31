import Foundation

/// Where files that arrive are kept.
protocol Inbox: Sendable {
    /// Whether this device receives files at all.
    var canReceive: Bool { get }
    /// Whether this process destroys keys that have done their work. Two at once would undo what the
    /// other does.
    var looksAfterKeys: Bool { get }
    /// Whether files from the owner's other devices are saved without asking.
    var savesAutomatically: Bool { get }
    /// Asks the owner for what saving this file takes, while they're looking.
    func prepare(for file: TransferInfo) async
    /// Puts a file that arrived where the owner keeps them. Throws if that can't be done now. The
    /// sender hears "Delivered" once this returns. It can be called again for a file that's saved
    /// already, if Bound was stopped before that was written down.
    func place(_ file: ArrivedFile) async throws
    /// Where a file was saved, if that's known.
    func savedPlace(of file: TransferInfo) -> SavedPlace?
    /// Whether this device couldn't hold a folder as it is, and has the ZIP.
    func isSavedAsZip(_ file: TransferInfo) -> Bool
    /// Forgets where files were saved.
    func forgetPlaces()
}

enum SavedPlace: Equatable {
    case photos
    /// In the Files app, with the file unless it was moved or deleted since.
    case files(URL?)
}

extension Inbox {
    var looksAfterKeys: Bool { canReceive }
    func prepare(for file: TransferInfo) async {}
    func savedPlace(of file: TransferInfo) -> SavedPlace? { nil }
    func isSavedAsZip(_ file: TransferInfo) -> Bool { false }
}
