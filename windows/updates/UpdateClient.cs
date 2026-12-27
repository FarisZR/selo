namespace Selo;

public sealed class UpdateClient(HttpClient http, UpdateFeed feed)
{
    public async Task<Release?> Check(Version current, CancellationToken token)
    {
        var xml = await http.GetByteArrayAsync(UpdateFeed.Latest, token);
        var ed = await http.GetStringAsync(UpdateFeed.Latest + ".signature", token);
        var ml = await http.GetByteArrayAsync(UpdateFeed.Latest + ".mldsa", token);
        var release = feed.Read(xml, ed, ml);
        return release.Version > current ? release : null;
    }

    public async Task<FileStream> Download(Release release, string path, CancellationToken token)
    {
        if (File.Exists(path))
        {
            try { return await Task.Run(() => release.OpenVerified(path), token); }
            catch (InvalidDataException) { File.Delete(path); }
        }

        using var response = await http.GetAsync(UpdateFeed.DownloadUrl(release.Version),
            HttpCompletionOption.ResponseHeadersRead, token);
        response.EnsureSuccessStatusCode();
        if (response.Content.Headers.ContentLength != release.Size)
            throw new InvalidDataException("Unexpected installer size.");

        // Never run a partial download, even after an interrupted restart.
        try
        {
            await using (var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                await response.Content.CopyToAsync(file, token);
            return await Task.Run(() => release.OpenVerified(path), token);
        }
        catch
        {
            File.Delete(path);
            throw;
        }
    }
}
