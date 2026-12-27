using System.Security.Cryptography;
using System.Text;
using System.Xml.Linq;
using NetSparkleUpdater;
using NetSparkleUpdater.AppCastHandlers;
using Org.BouncyCastle.Crypto.Parameters;
using Org.BouncyCastle.Crypto.Signers;
using Selo;

// Fast checks sign the small app host. Releases also verify the real installer.
var quick = args is ["--test"];
if (quick) args = [AppContext.BaseDirectory, "1.2.3", "--test"];
if (args.Length != 2 && args is not [_, _, "--test"])
    throw new ArgumentException("Expected a release directory and version, optionally followed by --test.");
var test = args is [_, _, "--test"];
var version = Version.Parse(args[1]);
var installer = quick ? Environment.ProcessPath! : Path.Combine(args[0], UpdateFeed.Installer);
var feed = Path.Combine(args[0], UpdateFeed.Feed);
var ed = new Ed25519PrivateKeyParameters(Seed("SELO_WINDOWS_PRIVATE_KEY"), 0);
var ml = MLDsaPrivateKeyParameters.FromSeed(MLDsaParameters.ml_dsa_65, Seed("SELO_WINDOWS_MLDSA_SEED"));

byte[] Seed(string name) => test ? RandomNumberGenerator.GetBytes(32)
    : Convert.FromBase64String(Environment.GetEnvironmentVariable(name) ?? throw new Exception($"Missing {name}"));

string Sign(byte[] data)
{
    var signer = new Ed25519Signer();
    signer.Init(true, ed);
    signer.BlockUpdate(data);
    return Convert.ToBase64String(signer.GenerateSignature());
}

var binary = File.ReadAllBytes(installer);
var item = XMLAppCastGenerator.GetXElement(new AppCastItem
{
    Title = $"Selo {version}", Version = version.ToString(), OperatingSystem = "windows",
    DownloadLink = UpdateFeed.DownloadUrl(version), UpdateSize = binary.Length,
    DownloadSignature = Sign(binary), PublicationDate = DateTime.UtcNow,
});
item.Element("enclosure")!.SetAttributeValue("sha384", Convert.ToHexString(SHA384.HashData(binary)));
var rss = new XElement("rss", new XAttribute("version", "2.0"),
    new XAttribute(XNamespace.Xmlns + "sparkle", XMLAppCastGenerator.SparkleNamespace),
    new XElement("channel", new XElement("title", "Selo"), item));
var xml = Encoding.UTF8.GetBytes(rss.ToString());
var edSignature = Sign(xml);
var signer = new MLDsaSigner(MLDsaParameters.ml_dsa_65, false);
signer.Init(true, ml);
signer.BlockUpdate(xml);
var mlSignature = signer.GenerateSignature();

// The deployed client must be able to verify the artifacts before we publish them.
var keys = test ? new UpdateFeed(Convert.ToBase64String(ed.GeneratePublicKey().GetEncoded()),
    Convert.ToBase64String(ml.GetPublicKeyEncoded())) : UpdateFeed.Production;
var release = keys.Read(xml, edSignature, mlSignature);
using (release.OpenVerified(installer)) { }
if (test)
{
    static void Reject(Action action)
    {
        try { action(); }
        catch (InvalidDataException) { return; }
        throw new Exception("Accepted an invalid update");
    }
    Reject(() => keys.Read(xml, "", mlSignature));
    Reject(() => UpdateFeed.Production.Read(xml, edSignature, mlSignature));
    Reject(() => keys.Read(xml, edSignature, new byte[mlSignature.Length]));
    Reject(() => keys.Read([.. xml, 32], edSignature, mlSignature));
    Reject(() => (release with { Hash = new string('0', 96) }).OpenVerified(installer));
    Reject(() => (release with { Signature = edSignature }).OpenVerified(installer));
    await UpdateChecks.Run(keys, release, xml, edSignature, mlSignature, binary);
    Console.WriteLine("Verified the installer and rejected invalid feeds, hashes and signatures.");
    return;
}

File.WriteAllBytes(feed, xml);
File.WriteAllText(feed + ".signature", edSignature);
File.WriteAllBytes(feed + ".mldsa", mlSignature);
