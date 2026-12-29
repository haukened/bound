import Foundation

/// Where files that arrive are kept.
protocol Inbox: Sendable {
    /// Whether this device receives files at all.
    var canReceive: Bool { get }
    /// Whether files from the owner's other devices are saved without asking.
    var savesAutomatically: Bool { get }
    /// Moves a file that arrived into the folder. Throws if the folder can't be used now.
    func place(_ file: ArrivedFile) throws
    /// Forgets where files were saved.
    func forgetPlaces()
}
