package us.hauken.bound

import android.Manifest.permission.BLUETOOTH_CONNECT
import android.Manifest.permission.BLUETOOTH_SCAN
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
import android.bluetooth.BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile.STATE_CONNECTED
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.os.Build
import java.nio.ByteBuffer
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.NANOSECONDS
import us.hauken.bound.android.Connection
import us.hauken.bound.android.Heard
import us.hauken.bound.android.NoBluetooth
import us.hauken.bound.android.Search
import us.hauken.bound.android.Seen
import us.hauken.bound.android.Bluetooth as ForEngine

/** The characteristic that carries the stream. */
val STREAM: UUID = UUID.fromString("2409E85A-084D-4815-9A70-6DD181391724")
/** What a device writes to, to hear a characteristic. */
val LISTENS: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
/** For each thing that the other device is asked. */
private const val SLOW = 15_000L
/** If Android has no room for another value by then, the device is gone. */
private const val TAKEN = 5_000L
/** The longest that Android takes, which leaves 512 bytes for a value. */
private const val LONGEST = 517

fun uuid(bytes: ByteArray): UUID = ByteBuffer.wrap(bytes).run { UUID(long, long) }
fun bytes(uuid: UUID): ByteArray = ByteBuffer.allocate(16).putLong(uuid.mostSignificantBits).putLong(uuid.leastSignificantBits).array()

/**
 * Bluetooth Low Energy, for a phone that connects to others. The window asks for the two permissions first. Bound never says
 * where a device is, so it needs none for the location.
 */
@SuppressLint("MissingPermission")
class Bluetooth(private val context: Context) : ForEngine {
    /** Android knows more about a device that it has seen than its address says. */
    private val seenHere = ConcurrentHashMap<ULong, BluetoothDevice>()

    private fun adapter() = (context.getSystemService(BluetoothManager::class.java)?.adapter ?: throw NoBluetooth.Missing()).also {
        if (listOf(BLUETOOTH_SCAN, BLUETOOTH_CONNECT).any { one -> context.checkSelfPermission(one) != PERMISSION_GRANTED }) throw NoBluetooth.NotAllowed()
        if (!it.isEnabled) throw NoBluetooth.Off()
    }

    override fun look(seen: Seen): Search {
        val scanner = adapter().bluetoothLeScanner ?: throw NoBluetooth.Off()
        seenHere.clear()
        val hears = object : ScanCallback() {
            override fun onScanResult(type: Int, result: ScanResult) {
                val services = result.scanRecord?.serviceUuids.orEmpty().map { bytes(it.uuid) }
                if (services.isEmpty()) return
                val address = result.device.address.replace(":", "").toULong(16)
                if (seenHere.size < 1000) seenHere[address] = result.device
                seen.found(address, services)
            }
            override fun onScanFailed(code: Int) = seen.failed(NoBluetooth.Failed(code.toUInt()))
        }
        scanner.startScan(null, ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build(), hears)
        return object : Search {
            override fun end() = try { scanner.stopScan(hears) } catch (_: Exception) { }
        }
    }

    override fun connect(address: ULong, service: ByteArray, heard: Heard): Connection {
        val device = seenHere[address] ?: adapter().getRemoteDevice(address.toString(16).padStart(12, '0').uppercase().chunked(2).joinToString(":"))
        adapter()
        return ToServer(heard).apply { try { open(context, device, uuid(service)) } catch (error: Exception) { end(); throw error } }
    }
}

/** Android answers one question after the other, on a thread of its own. */
@SuppressLint("MissingPermission")
private class ToServer(private val heard: Heard) : BluetoothGattCallback(), Connection {
    private enum class Step { CONNECTED, SIZE, SERVICES, LISTENING, WRITTEN }
    private class Answer(val step: Step?, val status: Int)

    private val answers = LinkedBlockingQueue<Answer>()
    private lateinit var gatt: BluetoothGatt
    private lateinit var stream: BluetoothGattCharacteristic
    /** Without any other word, a value has 20 bytes and 3 of Bluetooth's own. */
    @Volatile private var size = 23
    @Volatile private var isOver = false

    fun open(context: Context, device: BluetoothDevice, service: UUID) {
        gatt = device.connectGatt(context, false, this, BluetoothDevice.TRANSPORT_LE) ?: throw NoBluetooth.Failed(0u)
        check(Step.CONNECTED)
        gatt.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)
        // If the other device refuses, short values work too.
        if (gatt.requestMtu(LONGEST)) wait(Step.SIZE, SLOW)
        if (!gatt.discoverServices()) throw NoBluetooth.Failed(0u)
        check(Step.SERVICES)
        stream = gatt.getService(service)?.getCharacteristic(STREAM) ?: throw NoBluetooth.NoService()
        val listens = stream.getDescriptor(LISTENS) ?: throw NoBluetooth.NoService()
        if (!gatt.setCharacteristicNotification(stream, true) || !write(listens)) throw NoBluetooth.Failed(0u)
        check(Step.LISTENING)
    }

    override fun size() = (size - 3).coerceIn(0, 512).toUInt()

    @Synchronized override fun put(value: ByteArray, isAnswered: Boolean): Boolean {
        if (isOver || value.size > size().toInt()) return false
        val type = if (isAnswered) WRITE_TYPE_DEFAULT else WRITE_TYPE_NO_RESPONSE
        return try { write(value, type) && wait(Step.WRITTEN, TAKEN)?.status == BluetoothGatt.GATT_SUCCESS } catch (_: Exception) { false }
    }

    override fun end() {
        isOver = true
        answers.put(Answer(null, 0))
        if (::gatt.isInitialized) try { gatt.disconnect(); gatt.close() } catch (_: Exception) { }
    }

    private fun check(step: Step) {
        val status = (wait(step, SLOW) ?: throw NoBluetooth.Slow()).status
        if (status != BluetoothGatt.GATT_SUCCESS) throw NoBluetooth.Failed(status.toUInt())
    }

    /** Returns nothing if the time is over. */
    private fun wait(step: Step, most: Long): Answer? {
        val end = System.nanoTime() + most * 1_000_000
        while (true) {
            val answer = answers.poll(end - System.nanoTime(), NANOSECONDS) ?: return null
            if (answer.step == step) return answer
            // The device is gone, whatever this waited for. Whoever waits next hears it too.
            if (answer.step == null) { answers.put(answer); return Answer(step, answer.status.takeIf { it != 0 } ?: BluetoothGatt.GATT_FAILURE) }
        }
    }

    // Android changed how values are written in version 13.

    @Suppress("DEPRECATION")
    private fun write(listens: BluetoothGattDescriptor) =
        if (Build.VERSION.SDK_INT >= 33) gatt.writeDescriptor(listens, ENABLE_NOTIFICATION_VALUE) == BluetoothStatusCodes.SUCCESS
        else { listens.value = ENABLE_NOTIFICATION_VALUE; gatt.writeDescriptor(listens) }

    @Suppress("DEPRECATION")
    private fun write(value: ByteArray, type: Int) =
        if (Build.VERSION.SDK_INT >= 33) gatt.writeCharacteristic(stream, value, type) == BluetoothStatusCodes.SUCCESS
        else { stream.writeType = type; stream.value = value; gatt.writeCharacteristic(stream) }

    override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, state: Int) {
        if (state == STATE_CONNECTED) answers.put(Answer(Step.CONNECTED, status)) else {
            isOver = true
            answers.put(Answer(null, status))
            heard.gone()
        }
    }

    override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
        if (status == BluetoothGatt.GATT_SUCCESS) size = mtu
        answers.put(Answer(Step.SIZE, status))
    }

    override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) = answers.put(Answer(Step.SERVICES, status))
    override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) = answers.put(Answer(Step.LISTENING, status))
    override fun onCharacteristicWrite(gatt: BluetoothGatt, written: BluetoothGattCharacteristic, status: Int) = answers.put(Answer(Step.WRITTEN, status))

    override fun onCharacteristicChanged(gatt: BluetoothGatt, changed: BluetoothGattCharacteristic, value: ByteArray) = heard.arrived(value)

    @Deprecated("Android calls this up to version 12")
    @Suppress("DEPRECATION")
    override fun onCharacteristicChanged(gatt: BluetoothGatt, changed: BluetoothGattCharacteristic) = heard.arrived(changed.value ?: ByteArray(0))
}
