//! Bluetooth, as Windows gives it to apps. It decides nothing: see `bluetooth.rs`. Errors here are for the log,
//! and never say which device it was.
use std::{
    sync::{Arc, Weak, mpsc::channel},
    time::Duration,
};

use windows::{
    Devices::{
        Bluetooth::{Advertisement::*, GenericAttributeProfile::*, *},
        Radios::RadioState,
    },
    Foundation::{IAsyncOperation, TypedEventHandler},
    Storage::Streams::{DataReader, DataWriter, IBuffer},
    core::{Error, GUID, Result as Answer, RuntimeType},
};

use crate::bluetooth::{Doors, Inbox, Line};

/// Where a device nearby is. It changes this regularly.
pub struct Place {
    pub address: u64,
    kind: BluetoothAddressType,
}

/// The characteristic that carries the stream.
const STREAM: GUID = GUID::from_u128(0x2409E85A_084D_4815_9A70_6DD181391724);
/// Windows itself gives up on a device after 7 seconds, for each thing it's asked.
const SLOW: Duration = Duration::from_secs(15);
/// If Windows has no room for another value by then, the device is gone.
const TAKEN: Duration = Duration::from_secs(5);
const WRITTEN: GattCharacteristicProperties =
    GattCharacteristicProperties(GattCharacteristicProperties::Write.0 | GattCharacteristicProperties::WriteWithoutResponse.0);
/// "Request not supported". Some other errors make a system ask for its own pairing.
const REFUSED: u8 = 6;

fn said(error: Error) -> String {
    // Windows also answers with nothing.
    if error.code().is_ok() { "there is none".into() } else { error.to_string() }
}

fn wait<T: RuntimeType + Send + 'static>(operation: Answer<IAsyncOperation<T>>, time: Duration) -> Result<T, String> {
    let (done, result) = channel();
    operation.and_then(|operation| operation.when(move |result| drop(done.send(result)))).map_err(said)?;
    result.recv_timeout(time).map_err(|_| "no answer in time".to_owned())?.map_err(said)
}

fn guid(id: [u8; 16]) -> GUID {
    GUID::from_u128(u128::from_be_bytes(id))
}

fn read(buffer: &IBuffer) -> Answer<Vec<u8>> {
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(buffer)?.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

fn buffer(bytes: &[u8]) -> Answer<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

/// The PC's Bluetooth, if it can be used now.
fn adapter() -> Result<BluetoothAdapter, String> {
    let adapter = wait(BluetoothAdapter::GetDefaultAsync(), SLOW).map_err(|_| "this PC has no Bluetooth")?;
    if !adapter.IsLowEnergySupported().map_err(said)? {
        return Err("this PC's Bluetooth is too old, without Low Energy".into());
    }
    // If Windows doesn't say, what comes next does.
    let state = wait(adapter.GetRadioAsync(), SLOW).ok().and_then(|radio| radio.State().ok());
    if state.is_some_and(|state| state != RadioState::On) { Err("Bluetooth is off".into()) } else { Ok(adapter) }
}

/// Looks until it's dropped.
pub struct Watch(BluetoothLEAdvertisementWatcher);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

/// Says which services are advertised nearby, and where, again and again. Connects to nothing.
pub fn look(found: impl Fn(Place, [u8; 16]) + Send + Sync + 'static, failed: impl Fn(String) + Send + Sync + 'static) -> Result<Watch, String> {
    if !adapter()?.IsCentralRoleSupported().map_err(said)? {
        return Err("this PC's Bluetooth can't connect to other devices".into());
    }
    let start = || {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
        watcher.Received(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(move |_, seen| {
            let seen = seen.ok()?;
            let services = seen.Advertisement()?.ServiceUuids()?;
            for index in 0..services.Size()? {
                let place = Place { address: seen.BluetoothAddress()?, kind: seen.BluetoothAddressType()? };
                found(place, services.GetAt(index)?.to_u128().to_be_bytes());
            }
            Ok(())
        }))?;
        watcher.Stopped(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementWatcherStoppedEventArgs>::new(
            move |_, stopped| {
                let error = stopped.ok()?.Error()?;
                if error != BluetoothError::Success {
                    failed(format!("Windows stopped looking, {}", name(error)));
                }
                Ok(())
            },
        ))?;
        watcher.Start()?;
        Ok(Watch(watcher))
    };
    start().map_err(said)
}

fn name(error: BluetoothError) -> &'static str {
    match error {
        BluetoothError::RadioNotAvailable => "Bluetooth is off",
        BluetoothError::ResourceInUse => "another app uses it",
        BluetoothError::DisabledByPolicy => "a policy forbids it",
        BluetoothError::DisabledByUser => "the owner doesn't allow it",
        BluetoothError::NotSupported => "this PC can't do that",
        _ => "without a reason",
    }
}

/// Is found until this and every line of it is dropped.
pub struct Shown {
    provider: GattServiceProvider,
    stream: GattLocalCharacteristic,
}

impl Drop for Shown {
    fn drop(&mut self) {
        let _ = self.provider.StopAdvertising();
    }
}

/// Advertises this service, and lets others open streams.
pub fn show(service: [u8; 16], doors: Arc<Doors>, failed: impl Fn(String) + Send + Sync + 'static) -> Result<Arc<Shown>, String> {
    if !adapter()?.IsPeripheralRoleSupported().map_err(said)? {
        return Err("other devices can't find this PC's Bluetooth".into());
    }
    let made = wait(GattServiceProvider::CreateAsync(guid(service)), SLOW)?;
    let done = |error: Answer<BluetoothError>| match error.map_err(said)? {
        BluetoothError::Success => Ok(()),
        error => Err(format!("Windows can't show it, {}", name(error))),
    };
    done(made.Error())?;
    let provider = made.ServiceProvider().map_err(said)?;
    let parameters = || {
        let parameters = GattLocalCharacteristicParameters::new()?;
        parameters.SetCharacteristicProperties(WRITTEN | GattCharacteristicProperties::Notify)?;
        // Anything else would have the two systems pair first.
        parameters.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
        parameters.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
        Ok(parameters)
    };
    let parameters = parameters().map_err(said)?;
    let made = wait(provider.Service().and_then(|service| service.CreateCharacteristicAsync(STREAM, &parameters)), SLOW)?;
    done(made.Error())?;
    let shown = Arc::new(Shown { stream: made.Characteristic().map_err(said)?, provider });

    let start = || {
        let (way_back, writing) = (Arc::downgrade(&shown), doors.clone());
        shown.stream.WriteRequested(&TypedEventHandler::<GattLocalCharacteristic, GattWriteRequestedEventArgs>::new(move |_, written| {
            let written = written.ok()?;
            let deferral = written.GetDeferral()?;
            let answered = answer(written, &way_back, &writing);
            deferral.Complete()?;
            answered
        }))?;
        shown.stream.SubscribedClientsChanged(&TypedEventHandler::new(move |stream: windows::core::Ref<GattLocalCharacteristic>, _| {
            let clients = stream.ok()?.SubscribedClients()?;
            let devices: Answer<Vec<_>> = (0..clients.Size()?).map(|index| device(&clients.GetAt(index)?.Session()?)).collect();
            let devices = devices?;
            doors.keep(|device| devices.iter().any(|one| one == device));
            Ok(())
        }))?;
        shown.provider.AdvertisementStatusChanged(
            &TypedEventHandler::<GattServiceProvider, GattServiceProviderAdvertisementStatusChangedEventArgs>::new(move |_, changed| {
                let changed = changed.ok()?;
                let error = changed.Error()?;
                if changed.Status()? == GattServiceProviderAdvertisementStatus::Aborted || error != BluetoothError::Success {
                    failed(format!("Windows doesn't show it, {}", name(error)));
                }
                Ok(())
            }),
        )?;
        let parameters = GattServiceProviderAdvertisingParameters::new()?;
        parameters.SetIsConnectable(true)?;
        // Without this, the service isn't in what's advertised. With it, so is the PC's name.
        parameters.SetIsDiscoverable(true)?;
        shown.provider.StartAdvertisingWithParameters(&parameters)
    };
    start().map_err(said)?;
    Ok(shown)
}

/// What Windows calls the device at the other end.
fn device(session: &GattSession) -> Answer<String> {
    Ok(session.DeviceId()?.Id()?.to_string_lossy())
}

/// Takes what a device wrote, and says whether it may.
fn answer(written: &GattWriteRequestedEventArgs, shown: &Weak<Shown>, doors: &Arc<Doors>) -> Answer<()> {
    let request = written.GetRequestAsync()?.join()?;
    let device_name = device(&written.Session()?)?;
    let line = || {
        let shown = shown.upgrade()?;
        let clients = shown.stream.SubscribedClients().ok()?;
        let all = (0..clients.Size().ok()?).filter_map(|index| clients.GetAt(index).ok());
        let client = all.into_iter().find(|client| client.Session().and_then(|session| device(&session)).is_ok_and(|name| name == device_name))?;
        Some(Box::new(ToClient { shown, client }) as Box<dyn Line>)
    };
    let is_taken = doors.wrote(&device_name, request.Offset()?, &read(&request.Value()?)?, line);
    if request.Option()? != GattWriteOption::WriteWithResponse {
        return Ok(());
    }
    if is_taken { request.Respond() } else { request.RespondWithProtocolError(REFUSED) }
}

/// To a device that connected to this PC. Only it can hang up.
struct ToClient {
    shown: Arc<Shown>,
    client: GattSubscribedClient,
}

impl Line for ToClient {
    fn size(&self) -> usize {
        self.client.MaxNotificationSize().unwrap_or_default().into()
    }

    fn put(&self, value: &[u8], _: bool) -> bool {
        let sent = buffer(value).and_then(|value| self.shown.stream.NotifyValueForSubscribedClientAsync(&value, &self.client));
        wait(sent, TAKEN).and_then(|sent| sent.Status().map_err(said)).is_ok_and(|status| status == GattCommunicationStatus::Success)
    }
}

/// To a device that this PC connected to.
struct ToServer {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    session: GattSession,
    stream: GattCharacteristic,
    /// Windows forgets the wish for a fast connection without it. Windows 10 doesn't know such wishes.
    _wish: Option<BluetoothLEPreferredConnectionParametersRequest>,
}

impl Drop for ToServer {
    fn drop(&mut self) {
        // Windows disconnects a little after nobody uses the device any more.
        let _ = (self.service.Close(), self.session.Close(), self.device.Close());
    }
}

impl Line for ToServer {
    fn size(&self) -> usize {
        // Windows would send anything longer in parts.
        usize::from(self.session.MaxPduSize().unwrap_or_default()).saturating_sub(3)
    }

    fn put(&self, value: &[u8], is_answered: bool) -> bool {
        let option = if is_answered { GattWriteOption::WriteWithResponse } else { GattWriteOption::WriteWithoutResponse };
        let sent = buffer(value).and_then(|value| self.stream.WriteValueWithOptionAsync(&value, option));
        wait(sent, TAKEN).is_ok_and(|status| status == GattCommunicationStatus::Success)
    }
}

/// Connects to a device and listens to its stream. What it says goes to `inbox`.
pub fn connect(place: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Result<Box<dyn Line>, String> {
    let done = |what: &str, status: Answer<GattCommunicationStatus>| match status.map_err(said)? {
        GattCommunicationStatus::Success => Ok(()),
        GattCommunicationStatus::Unreachable => Err(format!("{what}: not reached")),
        _ => Err(format!("{what}: refused")),
    };
    let device = wait(BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(place.address, place.kind), SLOW)?;
    let wish = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().and_then(|fast| device.RequestPreferredConnectionParameters(&fast));
    let session = wait(device.BluetoothDeviceId().and_then(|id| GattSession::FromDeviceIdAsync(&id)), SLOW)?;
    session.SetMaintainConnection(true).map_err(said)?;
    // What Windows remembers may be of an earlier code.
    let found = wait(device.GetGattServicesForUuidWithCacheModeAsync(guid(service), BluetoothCacheMode::Uncached), SLOW)?;
    done("Service", found.Status())?;
    let service = found.Services().and_then(|all| all.GetAt(0)).map_err(|_| "it has no such service")?;
    let found = wait(service.GetCharacteristicsForUuidWithCacheModeAsync(STREAM, BluetoothCacheMode::Uncached), SLOW)?;
    done("Characteristic", found.Status())?;
    let stream = found.Characteristics().and_then(|all| all.GetAt(0)).map_err(|_| "it has no stream, perhaps an older version of Bound")?;

    let line = ToServer { device, service, session, stream, _wish: wish.ok() };
    let listen = || {
        let hung_up = inbox.clone();
        line.stream.ValueChanged(&TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(move |_, changed| {
            inbox.arrived(&read(&changed.ok()?.CharacteristicValue()?)?);
            Ok(())
        }))?;
        line.device.ConnectionStatusChanged(&TypedEventHandler::new(move |device: windows::core::Ref<BluetoothLEDevice>, _| {
            if device.ok()?.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
                hung_up.end();
            }
            Ok(())
        }))
    };
    listen().map_err(said)?;
    let notify = GattClientCharacteristicConfigurationDescriptorValue::Notify;
    done("Listening", Ok(wait(line.stream.WriteClientCharacteristicConfigurationDescriptorAsync(notify), SLOW)?))?;
    Ok(Box::new(line))
}
