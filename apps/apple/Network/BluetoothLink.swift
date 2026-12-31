import CoreBluetooth
import Foundation

private let log = Log("bluetooth")

/// Finds the other device over Bluetooth and opens connections to it, only while adding a device.
///
/// The showing device advertises one service, new for each session. The service says which channel to
/// open. The channel carries the same bytes as Wi-Fi does, so it needs no protection of its own.
/// Hasn't been tried between real devices yet: see P11 in docs/plan.md.
@MainActor
final class BluetoothLink: NSObject {
    enum Event {
        /// This may be the other device. Repeated while it's near.
        case found(UUID)
        case connection(Connections.Event)
    }

    /// The most devices to try. Anyone can advertise the same service.
    private static let most = 8
    private static let channelNumber = CBUUID(string: CBUUIDL2CAPPSMCharacteristicString)

    /// Whether Bluetooth is off, refused or missing. It isn't while the owner is still being asked.
    private(set) var isOff = false

    private let service: CBUUID
    private let handle: (Event) -> Void
    private var streams: StreamConnections!
    private var shower: CBPeripheralManager?
    private var finder: CBCentralManager?
    private var nearby: [UUID: CBPeripheral] = [:]
    /// The connections to devices nearby.
    private var numbers: [UUID: UInt64] = [:]
    /// Those that aren't open yet.
    private var opening: Set<UInt64> = []
    private var stopped = false

    /// Doesn't use Bluetooth yet. `service` is the 16 bytes of its UUID.
    init(service: Data, handle: @escaping (Event) -> Void) {
        self.service = CBUUID(data: service)
        self.handle = handle
        super.init()
        streams = StreamConnections { [weak self] event in
            if case .closed(let number) = event { self?.closed(number) } else { self?.handle(.connection(event)) }
        }
    }

    /// Waits for the other device. The system asks the owner the first time.
    func listen() {
        guard mayUse() else { return }
        shower = CBPeripheralManager(delegate: self, queue: nil, options: [CBPeripheralManagerOptionShowPowerAlertKey: false])
    }

    /// Looks for the other device. The system asks the owner the first time.
    func find() {
        guard mayUse() else { return }
        finder = CBCentralManager(delegate: self, queue: nil, options: [CBCentralManagerOptionShowPowerAlertKey: false])
    }

    /// Connects to a device that was found, if it's still known.
    func connect(to id: UUID) -> UInt64? {
        guard !stopped, numbers[id] == nil, let finder, finder.state == .poweredOn, let device = nearby[id] else { return nil }
        let number = streams.newNumber()
        numbers[id] = number
        opening.insert(number)
        device.delegate = self
        finder.connect(device)
        // The system would keep trying forever.
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(10))
            if let self, self.opening.contains(number) { self.lost(number) }
        }
        return number
    }

    func send(_ bytes: Data, on number: UInt64) { streams.send(bytes, on: number) }

    /// Closes a connection once everything is sent. The device can be connected to again.
    func close(_ number: UInt64) {
        if let id = numbers.first(where: { $1 == number })?.key { numbers[id] = nil }
        streams.close(number)
    }

    /// Gives up on a connection, as if the other side had closed it.
    func lost(_ number: UInt64) {
        if opening.contains(number) { closed(number) } else { streams.lost(number) }
    }

    func stop() {
        guard !stopped else { return }
        stopped = true
        if let shower, shower.state == .poweredOn {
            shower.stopAdvertising()
            shower.removeAllServices()
        }
        if let finder, finder.state == .poweredOn { finder.stopScan() }
        streams.closeAll()
        // The last bytes need everything to stay a little longer.
        Task {
            try? await Task.sleep(for: .seconds(6))
            if let finder, finder.state == .poweredOn { nearby.values.forEach(finder.cancelPeripheralConnection) }
            (shower, finder) = (nil, nil)
        }
    }

    /// Whether to go near Bluetooth at all.
    private func mayUse() -> Bool {
        isOff = isBluetoothMissing()
        return !isOff && !stopped
    }

    private func changed(to state: CBManagerState) {
        switch state {
        case .poweredOn: isOff = false
        case .poweredOff, .unauthorized, .unsupported: isOff = true
        // It's about to say something else.
        default: break
        }
        log.debug("State", .number(state.rawValue))
    }

    /// The connection to this device, if it's still being opened.
    private func openingNumber(_ device: CBPeripheral) -> UInt64? {
        guard !stopped, let number = numbers[device.identifier], opening.contains(number) else { return nil }
        return number
    }

    private func closed(_ number: UInt64) {
        opening.remove(number)
        if let id = numbers.first(where: { $1 == number })?.key {
            numbers[id] = nil
            // It's found again if it's still there, perhaps with another ID.
            if let device = nearby.removeValue(forKey: id), let finder, finder.state == .poweredOn { finder.cancelPeripheralConnection(device) }
        }
        handle(.connection(.closed(number)))
    }
}

/// Without the usage text, as in the tests, the system would end the app. The simulator has no Bluetooth.
private func isBluetoothMissing() -> Bool {
    #if targetEnvironment(simulator)
    true
    #else
    Bundle.main.object(forInfoDictionaryKey: "NSBluetoothAlwaysUsageDescription") == nil || [.denied, .restricted].contains(CBManager.authorization)
    #endif
}

/// Sees which services are advertised nearby, without connecting to anything.
@MainActor
final class BluetoothScan: NSObject {
    /// Whether it sees nothing, because Bluetooth is off, missing or not allowed.
    private(set) var isOff: Bool
    private var finder: CBCentralManager?
    private var services: Set<Data> = []

    override init() {
        // The owner is asked once the code is on screen, and has more time then.
        isOff = isBluetoothMissing() || CBManager.authorization == .notDetermined
        super.init()
        if !isOff { finder = CBCentralManager(delegate: self, queue: nil, options: [CBCentralManagerOptionShowPowerAlertKey: false]) }
    }

    /// Returns what it saw.
    func stop() -> Set<Data> {
        if let finder, finder.state == .poweredOn { finder.stopScan() }
        finder = nil
        return services
    }
}

// The managers get no queue of their own, so they call these on the main one.

extension BluetoothLink: @preconcurrency CBPeripheralManagerDelegate {
    func peripheralManagerDidUpdateState(_ manager: CBPeripheralManager) {
        changed(to: manager.state)
        guard manager.state == .poweredOn, !stopped else { return }
        // Turning Bluetooth off forgets everything, so this starts from nothing each time. The
        // system's own pairing and encryption aren't used: they'd ask the owner, and prove less.
        manager.publishL2CAPChannel(withEncryption: false)
    }

    func peripheralManager(_ manager: CBPeripheralManager, didPublishL2CAPChannel channel: CBL2CAPPSM, error: (any Error)?) {
        guard !stopped, !failed(error) else { return }
        let number = CBMutableCharacteristic(
            type: Self.channelNumber, properties: .read, value: ChannelNumber(channel).bytes, permissions: .readable
        )
        let service = CBMutableService(type: service, primary: true)
        service.characteristics = [number]
        manager.removeAllServices()
        manager.add(service)
    }

    func peripheralManager(_ manager: CBPeripheralManager, didAdd service: CBService, error: (any Error)?) {
        guard !stopped, !failed(error) else { return }
        // Nothing else, above all no name.
        manager.startAdvertising([CBAdvertisementDataServiceUUIDsKey: [self.service]])
    }

    func peripheralManagerDidStartAdvertising(_ manager: CBPeripheralManager, error: (any Error)?) {
        if !failed(error) { log.debug("Advertising") }
    }

    func peripheralManager(_ manager: CBPeripheralManager, didOpen channel: CBL2CAPChannel?, error: (any Error)?) {
        guard !stopped, let channel, error == nil else { return }
        streams.start(channel.inputStream, channel.outputStream, owner: channel)
    }

    /// Without its service, this device can't be reached, whatever the reason.
    private func failed(_ error: (any Error)?) -> Bool {
        guard let error else { return false }
        log.error("Can't be found", .error(error))
        isOff = true
        return true
    }
}

extension BluetoothLink: @preconcurrency CBCentralManagerDelegate {
    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        changed(to: manager.state)
        guard !stopped else { return }
        if manager.state == .poweredOn {
            manager.scanForPeripherals(withServices: [service], options: [CBCentralManagerScanOptionAllowDuplicatesKey: true])
        } else {
            for number in numbers.values { lost(number) }
            nearby = [:]
        }
    }

    func centralManager(_ manager: CBCentralManager, didDiscover device: CBPeripheral, advertisementData: [String: Any], rssi: NSNumber) {
        let id = device.identifier
        guard !stopped, nearby[id] != nil || nearby.count < Self.most else { return }
        if nearby[id] == nil { nearby[id] = device }
        handle(.found(id))
    }

    func centralManager(_ manager: CBCentralManager, didConnect device: CBPeripheral) {
        if openingNumber(device) != nil { device.discoverServices([service]) }
    }

    func centralManager(_ manager: CBCentralManager, didFailToConnect device: CBPeripheral, error: (any Error)?) {
        if let number = numbers[device.identifier] { lost(number) }
    }

    func centralManager(_ manager: CBCentralManager, didDisconnectPeripheral device: CBPeripheral, error: (any Error)?) {
        if let number = numbers[device.identifier] { lost(number) }
    }
}

extension BluetoothLink: @preconcurrency CBPeripheralDelegate {
    func peripheral(_ device: CBPeripheral, didDiscoverServices error: (any Error)?) {
        guard let number = openingNumber(device) else { return }
        guard let found = device.services?.first(where: { $0.uuid == service }) else { return lost(number) }
        device.discoverCharacteristics([Self.channelNumber], for: found)
    }

    func peripheral(_ device: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: (any Error)?) {
        guard let number = openingNumber(device) else { return }
        guard let found = service.characteristics?.first(where: { $0.uuid == Self.channelNumber }) else { return lost(number) }
        device.readValue(for: found)
    }

    func peripheral(_ device: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: (any Error)?) {
        guard let number = openingNumber(device) else { return }
        guard error == nil, let channel = characteristic.value.flatMap({ ChannelNumber($0) }) else { return lost(number) }
        device.openL2CAPChannel(channel.value)
    }

    func peripheral(_ device: CBPeripheral, didOpen channel: CBL2CAPChannel?, error: (any Error)?) {
        guard let number = openingNumber(device) else { return }
        guard let channel, error == nil else { return lost(number) }
        guard streams.start(channel.inputStream, channel.outputStream, owner: channel, as: number) else { return lost(number) }
        opening.remove(number)
    }
}

extension BluetoothScan: @preconcurrency CBCentralManagerDelegate {
    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        // The service that a device advertises depends on its code, so this can't ask for certain ones.
        if manager.state == .poweredOn { manager.scanForPeripherals(withServices: nil) } else { isOff = manager.state != .unknown && manager.state != .resetting }
    }

    func centralManager(_ manager: CBCentralManager, didDiscover device: CBPeripheral, advertisementData: [String: Any], rssi: NSNumber) {
        let found = advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID] ?? []
        services.formUnion(found.map(\.data).filter { $0.count == 16 })
    }
}
