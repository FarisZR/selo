using System.Net;
using System.Text;
using Selo;

// Exercise the production downloader without contacting GitHub or using release secrets.
sealed class UpdateChecks(Dictionary<string, byte[]> assets) : HttpMessageHandler
{
    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token)
    {
        token.ThrowIfCancellationRequested();
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
        {
            Content = new ByteArrayContent(assets[request.RequestUri!.AbsoluteUri])
        });
    }

    public static async Task Run(UpdateFeed keys, Release release, byte[] xml, string ed, byte[] ml, byte[] binary)
    {
        var url = UpdateFeed.DownloadUrl(release.Version);
        var assets = new Dictionary<string, byte[]>
        {
            [UpdateFeed.Latest] = xml,
            [UpdateFeed.Latest + ".signature"] = Encoding.UTF8.GetBytes(ed),
            [UpdateFeed.Latest + ".mldsa"] = ml,
            [url] = binary
        };
        using var http = new HttpClient(new UpdateChecks(assets)) { MaxResponseContentBufferSize = 65536 };
        var client = new UpdateClient(http, keys);
        if (await client.Check(release.Version, default) != null ||
            await client.Check(new Version(65535, 0, 0), default) != null ||
            await client.Check(new Version(0, 0, 0), default) != release)
            throw new Exception("Incorrect update offered");

        var temp = Directory.CreateTempSubdirectory();
        try
        {
            var path = Path.Combine(temp.FullName, UpdateFeed.Installer);
            binary[0] ^= 1;
            try
            {
                using var invalid = await client.Download(release, path, default);
                throw new Exception("Accepted a changed installer");
            }
            catch (InvalidDataException) { }
            if (File.Exists(path)) throw new Exception("Saved an invalid installer");
            binary[0] ^= 1;
            File.WriteAllText(path, "interrupted");
            using (await client.Download(release, path, default)) { }
            assets.Remove(url);
            using var cached = await client.Download(release, path, default);
        }
        finally { temp.Delete(true); }
    }
}
