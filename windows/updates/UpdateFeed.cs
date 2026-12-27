using System.Security.Cryptography;
using System.Xml.Linq;
using NetSparkleUpdater.AppCastHandlers;
using NetSparkleUpdater.Enums;
using NetSparkleUpdater.SignatureVerifiers;
using Org.BouncyCastle.Crypto.Parameters;
using Org.BouncyCastle.Crypto.Signers;

namespace Selo;

public sealed record UpdateFeed(string EdKey, string MlKey)
{
    const string Releases = "https://github.com/FarisZR/selo/releases";
    public const string Installer = "selo-windows-x86_64-setup.exe";
    public const string Feed = "selo-windows.xml";
    public const string Latest = $"{Releases}/latest/download/{Feed}";
    public static string DownloadUrl(Version version) => $"{Releases}/download/v{version}/{Installer}";

    public static UpdateFeed Production { get; } = new(Key("UpdateKey.pub"), Key("UpdateKey.mldsa.pub"));

    static string Key(string resource)
    {
        using var reader = new StreamReader(typeof(UpdateFeed).Assembly.GetManifestResourceStream(resource)!);
        return reader.ReadToEnd().Trim();
    }

    // Bind the version, URL, size and installer digest to BOTH release keys.
    public Release Read(byte[] xml, string edSignature, byte[] mlSignature)
    {
        var ed = new Ed25519Checker(SecurityMode.Strict, EdKey, publicKeyFile: null);
        var ml = new MLDsaSigner(MLDsaParameters.ml_dsa_65, false);
        ml.Init(false, MLDsaPublicKeyParameters.FromEncoding(MLDsaParameters.ml_dsa_65, Convert.FromBase64String(MlKey)));
        ml.BlockUpdate(xml);
        if (ed.VerifySignature(edSignature, xml) != ValidationResult.Valid || !ml.VerifySignature(mlSignature))
            throw new InvalidDataException("Could not verify the update.");

        var node = XElement.Load(new MemoryStream(xml)).Element("channel")!.Elements("item").Single();
        var item = new XMLAppCastGenerator().ReadAppCastItem(node);
        var hash = (string?)node.Element("enclosure")?.Attribute("sha384");
        if (!Version.TryParse(item.Version, out var version) || version.Build < 0 || version.Revision >= 0 ||
            version.ToString() != item.Version || item.DownloadLink != DownloadUrl(version) ||
            item.OperatingSystem != "windows" || item.UpdateSize is <= 0 or > 268435456 ||
            string.IsNullOrEmpty(item.DownloadSignature) || hash?.Length != 96)
            throw new InvalidDataException("Invalid Selo release.");
        return new Release(version, item.UpdateSize, hash, item.DownloadSignature, EdKey);
    }
}

public sealed record Release(Version Version, long Size, string Hash, string Signature, string EdKey)
{
    // Keep the file locked against writes and replacement through Process.Start.
    public FileStream OpenVerified(string path)
    {
        var file = File.OpenRead(path);
        try
        {
            var checker = new Ed25519Checker(SecurityMode.Strict, EdKey, publicKeyFile: null, readFileBeingVerifiedInChunks: true);
            if (file.Length != Size || Convert.ToHexString(SHA384.HashData(file)) != Hash ||
                checker.VerifySignatureOfFile(Signature, path) != ValidationResult.Valid)
                throw new InvalidDataException("Could not verify the installer.");
            return file;
        }
        catch
        {
            file.Dispose();
            throw;
        }
    }
}
