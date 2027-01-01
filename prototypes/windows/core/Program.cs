// Calls Bound's core from C#: sets up an identity with keys that C# holds, and reads it again.
using System.Diagnostics;
using System.Security.Cryptography;
using uniffi.bound_ffi;

using var signing = MLDsa.GenerateKey(MLDsaAlgorithm.MLDsa65);
using var admin = MLDsa.GenerateKey(MLDsaAlgorithm.MLDsa65);
using var mlKem = MLKem.GenerateKey(MLKemAlgorithm.MLKem768);
using var p256 = ECDiffieHellman.Create(ECCurve.NamedCurves.nistP256);
var point = p256.ExportParameters(false).Q;
byte[] agreement = [.. mlKem.ExportEncapsulationKey(), 4, .. point.X!, .. point.Y!];
var keys = new DeviceKeys(signing.ExportMLDsaPublicKey(), agreement, admin.ExportMLDsaPublicKey(), false);

var folder = Directory.CreateTempSubdirectory("bound");
var path = Path.Combine(folder.FullName, "bound.sqlite");
using var store = BoundStore.Open(path);
Check("a new store has no identity", store.Identity(keys, []) is null);

var signer = new Signer(signing);
var made = BoundFfiMethods.NewIdentity(keys, "Prüfgerät 💻", 100, signer);
Check("the core asked C# to sign", signer.Calls == 1);
Check("there are 24 recovery words", made.Words.Length == 24);
var secret = made.Change.NewSecret()!;
using var identity = made.Change.Finish(store, admin.SignData(made.Change.ToSign()));
Check("the device has its name", identity.Devices() is [{ Name: "Prüfgerät 💻", IsThisDevice: true }]);

using var again = store.Identity(keys, [secret.Bytes])!;
Check("it's the same identity after loading", again.Id().SequenceEqual(identity.Id()) && again.RecoveryKeyId() == made.KeyId);

Check("an empty name is refused as such", Refused(() => BoundFfiMethods.NewIdentity(keys, " ", 100, signer)) is BoundException.Invalid);
Check("a signer that can't sign is reported", Refused(() => BoundFfiMethods.NewIdentity(keys, "PC", 100, new Signer(null))) is BoundException.Unavailable);

const int times = 100_000;
var clock = Stopwatch.StartNew();
for (var i = 0; i < times; i++) BoundFfiMethods.MostDevices();
Console.WriteLine($"a call into the core takes {clock.Elapsed.TotalNanoseconds / times:F0} ns");

static void Check(string what, bool right)
{
    Console.WriteLine($"{(right ? "ok" : "WRONG")}: {what}");
    if (!right) Environment.Exit(1);
}

static Exception? Refused(Action action)
{
    try { action(); return null; }
    catch (Exception error) { return error; }
}

/// Signs for the core. The app's private keys stay on this side.
sealed class Signer(MLDsa? key) : DeviceSigner
{
    public int Calls { get; private set; }

    public byte[]? Sign(byte[] message)
    {
        Calls++;
        return key?.SignData(message);
    }
}
