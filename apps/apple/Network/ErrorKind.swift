import Foundation

extension Error {
    /// What went wrong, for the log. The full description can name files and folders.
    var kind: String {
        if let error = self as? BoundError { return String(reflecting: error) }
        let error = self as NSError
        return "\(error.domain) \(error.code)"
    }
}
