using System.Collections.Generic;
using System.Globalization;
using System.Text.Json;

namespace Selo;

static class Strings
{
    static readonly Dictionary<string, string> catalog = Load();

    static Dictionary<string, string> Load()
    {
        var culture = CultureInfo.CurrentUICulture;
        var language = culture.TwoLetterISOLanguageName;
        var tag = language switch
        {
            "pt" => "pt-BR",
            "zh" when culture.Parent.Name != "zh-Hant" && culture.Name != "zh-Hant" => "zh-Hans",
            _ => language
        };
        using var stream = typeof(Strings).Assembly.GetManifestResourceStream($"Selo.{tag}.json");
        return stream == null ? [] : JsonSerializer.Deserialize<Dictionary<string, string>>(stream)!;
    }

    public static string Tr(string key, params object[] args)
    {
        var text = catalog.GetValueOrDefault(key, key);
        return args.Length == 0 ? text : string.Format(CultureInfo.CurrentCulture, text, args);
    }
}
