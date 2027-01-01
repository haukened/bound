//! Bluetooth, as Windows gives it to apps. It decides nothing: see `bluetooth.rs`. Errors here are for the log,
//! and never say which device it was.
use std::{
    sync::{Arc, mpsc::channel},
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

use crate::{
    bluetooth::{Inbox, Line},
    failure::{Done, Failure},
};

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

fn other(what: &'static str) -> Failure {
    Failure::Other(what, None)
}

fn said(error: Error) -> Failure {
    // Windows also answers with nothing.
    if error.code().is_ok() { other("bluetooth nothing") } else { Failure::Other("bluetooth", Some(error.code().0 as u32)) }
}

fn wait<T: RuntimeType + Send + 'static>(operation: Answer<IAsyncOperation<T>>, time: Duration) -> Done<T> {
    let (done, result) = channel();
    operation.and_then(|operation| operation.when(move |result| drop(done.send(result)))).map_err(said)?;
    result.recv_timeout(time).map_err(|_| other("bluetooth slow"))?.map_err(said)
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
fn adapter() -> Done<BluetoothAdapter> {
    let adapter = wait(BluetoothAdapter::GetDefaultAsync(), SLOW).map_err(|_| other("bluetooth missing"))?;
    if !adapter.IsLowEnergySupported().map_err(said)? {
        return Err(other("bluetooth without low energy"));
    }
    // If Windows doesn't say, what comes next does.
    let state = wait(adapter.GetRadioAsync(), SLOW).ok().and_then(|radio| radio.State().ok());
    if state.is_some_and(|state| state != RadioState::On) { Err(other("bluetooth off")) } else { Ok(adapter) }
}

/// Looks until it's dropped.
pub struct Watch(BluetoothLEAdvertisementWatcher);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

/// Says which services are advertised nearby, and where, again and again. Connects to nothing.
pub fn look(found: impl Fn(Place, [u8; 16]) + Send + Sync + 'static, failed: impl Fn(Failure) + Send + Sync + 'static) -> Done<Watch> {
    if !adapter()?.IsCentralRoleSupported().map_err(said)? {
        return Err(other("bluetooth cannot connect"));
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
                    failed(Failure::Other("bluetooth stopped", Some(error.0 as u32)));
                }
                Ok(())
            },
        ))?;
        watcher.Start()?;
        Ok(Watch(watcher))
    };
    start().map_err(said)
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
pub fn connect(place: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Done<Box<dyn Line>> {
    // 1 is that it wasn't reached, 2 an error from the other device, and 3 that Windows doesn't allow it.
    let done = |what: &'static str, status: Answer<GattCommunicationStatus>| match status.map_err(said)? {
        GattCommunicationStatus::Success => Ok(()),
        status => Err(Failure::Other(what, Some(status.0 as u32))),
    };
    let device = wait(BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(place.address, place.kind), SLOW)?;
    let wish = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().and_then(|fast| device.RequestPreferredConnectionParameters(&fast));
    let session = wait(device.BluetoothDeviceId().and_then(|id| GattSession::FromDeviceIdAsync(&id)), SLOW)?;
    session.SetMaintainConnection(true).map_err(said)?;
    // What Windows remembers may be of an earlier code.
    let found = wait(device.GetGattServicesForUuidWithCacheModeAsync(guid(service), BluetoothCacheMode::Uncached), SLOW)?;
    done("bluetooth service", found.Status())?;
    let service = found.Services().and_then(|all| all.GetAt(0)).map_err(|_| other("bluetooth no service"))?;
    let found = wait(service.GetCharacteristicsForUuidWithCacheModeAsync(STREAM, BluetoothCacheMode::Uncached), SLOW)?;
    done("bluetooth characteristic", found.Status())?;
    let stream = found.Characteristics().and_then(|all| all.GetAt(0)).map_err(|_| other("bluetooth no stream"))?;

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
    done("bluetooth listening", Ok(wait(line.stream.WriteClientCharacteristicConfigurationDescriptorAsync(notify), SLOW)?))?;
    Ok(Box::new(line))
}
