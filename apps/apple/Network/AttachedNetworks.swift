import Foundation
import Network

/// Whether there's a network, or Wi-Fi is at least on. Two Apple devices can then find each other
/// without a network, over a link of their own called awdl0. No API says it more directly.
func mayReachNetwork() -> Bool {
    guard attachedNetworks().isEmpty else { return true }
    var first: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&first) == 0 else { return true }
    defer { freeifaddrs(first) }
    return sequence(first: first) { $0?.pointee.ifa_next }.contains { item in
        guard let item = item?.pointee else { return false }
        return Int32(item.ifa_flags) & IFF_UP != 0 && String(cString: item.ifa_name) == "awdl0"
    }
}

/// The Wi-Fi and wired networks this device is directly attached to.
func attachedNetworks() -> [AttachedNetwork] {
    var first: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&first) == 0 else { return [] }
    defer { freeifaddrs(first) }
    return sequence(first: first) { $0?.pointee.ifa_next }.compactMap { item in
        guard let item = item?.pointee, let address = item.ifa_addr, let mask = item.ifa_netmask else { return nil }
        // VPNs and cellular are point to point. The others here are Apple's own device-to-device links.
        let flags = Int32(item.ifa_flags)
        guard flags & IFF_UP != 0, flags & IFF_BROADCAST != 0, flags & (IFF_LOOPBACK | IFF_POINTOPOINT) == 0 else { return nil }
        let interface = String(cString: item.ifa_name)
        guard !["awdl", "llw", "ap"].contains(where: interface.hasPrefix) else { return nil }
        switch Int32(address.pointee.sa_family) {
        case AF_INET:
            let ip = address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin_addr) { Data($0) } }
            let bits = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee.sin_addr.s_addr.nonzeroBitCount }
            return IPv4Address(ip).map { AttachedNetwork(ip: "\($0)", prefix: UInt8(bits)) }
        case AF_INET6:
            let ip = address.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { withUnsafeBytes(of: $0.pointee.sin6_addr) { Data($0) } }
            let bits = mask.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) {
                withUnsafeBytes(of: $0.pointee.sin6_addr) { $0.reduce(0) { $0 + $1.nonzeroBitCount } }
            }
            // Link-local addresses mean nothing without the interface, and Bonjour covers them.
            guard let address = IPv6Address(ip), !address.isLinkLocal else { return nil }
            return AttachedNetwork(ip: "\(address)", prefix: UInt8(bits))
        default: return nil
        }
    }
    // IPv4 first: a QR code has room for two.
    .sorted { $0.ip.contains(".") && !$1.ip.contains(".") }
}
