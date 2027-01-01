import CoreBluetooth
import Foundation

private let log = Log("bluetooth")

/// Finds the other device over Bluetooth and opens connections to it, only while adding a device.
///
/// The showing device advertises one service, new for each session. The service says which channel to
/// open. A PC has no channels, so there's also a characteristic that carries a stream in pieces. Both
/// carry the same bytes as Wi-Fi does, so they need no protection of their own.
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
    private static let stream = CBUUID(string: "2409E85A-084D-4815-9A70-6DD181391724")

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
    /// What others write to and hear from, while this device shows a code.
    private var streamHere: CBMutableCharacteristic?
    private lazy var door = PieceDoor(
        size: { [weak self] in self?.listener($0)?.maximumUpdateValueLength ?? 0 },
        put: { [weak self] value, device in
            guard let self, let shower = self.shower, let stream = self.streamHere, let listener = self.listener(device) else { return false }
            return shower.updateValue(value, for: stream, onSubscribedCentrals: [listener])
        },
        start: { [weak self] in
            guard let self, !self.stopped else { return false }
            return self.streams.start($0)
        }
    )
    /// The streams to devices nearby that have no channel.
    private var pipes: [UUID: PiecePipe] = [:]
    /// The last stream's number. The first is any, so that it says nothing.
    private var lastStream = UInt8.random(in: 0...255)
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
        if let shower, shower.state == .poweredOn { shower.stopAdvertising() }
        if let finder, finder.state == .poweredOn { finder.stopScan() }
        streams.closeAll()
        // The last bytes need everything to stay a little longer, also the service.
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

    /// The device that listens to this one's stream, if it still does.
    private func listener(_ device: UUID) -> CBCentral? {
        streamHere?.subscribedCentrals?.first { $0.identifier == device }
    }

    /// Carries the connection in pieces, now that this device listens to the other's stream.
    private func begin(_ number: UInt64, with device: CBPeripheral, on characteristic: CBCharacteristic) {
        lastStream &+= 1
        let id = device.identifier
        // The size is that of one packet. The system would send anything longer in parts.
        let radio = PiecePipe.Radio(size: { device.maximumWriteValueLength(for: .withoutResponse) }, put: {
            guard device.state == .connected else { return false }
            device.writeValue($0, for: characteristic, type: .withResponse)
            return true
        }, closed: { [weak self] pipe in
            if self?.pipes[id] === pipe { self?.pipes[id] = nil }
        })
        let pipe = PiecePipe(stream: lastStream, begins: true, radio: radio)
        pipes[id] = pipe
        guard streams.start(pipe, as: number) else { return lost(number) }
        opening.remove(number)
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
        if manager.state != .poweredOn { door.allLeft() }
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
        let stream = CBMutableCharacteristic(type: Self.stream, properties: [.write, .indicate], value: nil, permissions: .writeable)
        streamHere = stream
        let service = CBMutableService(type: service, primary: true)
        service.characteristics = [number, stream]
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

    func peripheralManager(_ manager: CBPeripheralManager, central: CBCentral, didSubscribeTo characteristic: CBCharacteristic) {
        // Every piece waits for an answer, so this decides how fast it is.
        manager.setDesiredConnectionLatency(.low, for: central)
    }

    func peripheralManager(_ manager: CBPeripheralManager, central: CBCentral, didUnsubscribeFrom characteristic: CBCharacteristic) {
        door.left(central.identifier)
    }

    func peripheralManager(_ manager: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
        guard let first = requests.first else { return }
        // Several at once are the parts of a value that's too long. There's one answer to all of them.
        let isTaken = requests.allSatisfy { request in
            let device = request.central.identifier
            return request.characteristic.uuid == Self.stream && listener(device) != nil
                && door.wrote(request.value ?? Data(), offset: request.offset, by: device)
        }
        // Some other errors make a system ask for its own pairing.
        manager.respond(to: first, withResult: isTaken ? .success : .requestNotSupported)
    }

    func peripheralManagerIsReady(toUpdateSubscribers manager: CBPeripheralManager) { door.ready() }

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
        device.discoverCharacteristics([Self.channelNumber, Self.stream], for: found)
    }

    func peripheral(_ device: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: (any Error)?) {
        guard let number = openingNumber(device) else { return }
        let all = service.characteristics ?? []
        // A channel is faster, but a PC has none.
        if let found = all.first(where: { $0.uuid == Self.channelNumber }) { return device.readValue(for: found) }
        guard let found = all.first(where: { $0.uuid == Self.stream }), found.properties.isSuperset(of: [.write, .indicate]) else { return lost(number) }
        if found.isNotifying { begin(number, with: device, on: found) } else { device.setNotifyValue(true, for: found) }
    }

    func peripheral(_ device: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic, error: (any Error)?) {
        guard let number = numbers[device.identifier], characteristic.uuid == Self.stream else { return }
        if error != nil || !characteristic.isNotifying {
            lost(number)
        } else if opening.contains(number), !stopped {
            begin(number, with: device, on: characteristic)
        }
    }

    func peripheral(_ device: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic, error: (any Error)?) {
        guard let pipe = pipes[device.identifier] else { return }
        if error == nil { pipe.ready() } else { pipe.cut() }
    }

    func peripheral(_ device: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: (any Error)?) {
        if characteristic.uuid == Self.stream {
            guard let pipe = pipes[device.identifier] else { return }
            guard error == nil, let (piece, stream) = characteristic.value.flatMap({ Piece.read($0) }) else { return pipe.cut() }
            // The one before it may still have something to say.
            if stream == pipe.stream { pipe.arrived(piece) }
            return
        }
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
