"""Build native string resources from the shared English-keyed catalogs."""
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree as ET

HERE = Path(__file__).resolve().parent
ANDROID = HERE.parent / "android/app/src/main/res/values/strings.xml"
SLOTS = re.compile(r"\{(\d+)\}")
USAGE = {
    "NSCameraUsageDescription": "Scan a code to pair a device or send a one-time transfer.",
    "NSLocalNetworkUsageDescription": "Find and connect to your devices on the same Wi-Fi.",
}


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate translation key")
    return result


def read(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)


def catalogs(*, informal=False):
    for path in sorted(HERE.glob("*.json")):
        strings = read(path)
        variant = HERE / "informal" / path.name
        if informal and variant.exists():
            strings.update(read(variant))
        yield path.stem, strings


def android_key(text):
    return re.sub(r"%(\d+)\$[sd]", lambda m: "{%d}" % (int(m[1]) - 1), text).replace("%%", "%")


def check():
    translations = dict(catalogs())
    if not translations:
        raise ValueError("No translation catalogs found")
    keys = set(USAGE.values())
    keys.update(android_key(i.text) for i in ET.parse(ANDROID).getroot() if i.get("translatable") != "false")
    for strings in translations.values():
        keys.update(strings)
    variants = {}
    for path in (HERE / "informal").glob("*.json"):
        if path.stem not in translations:
            raise ValueError(f"No base catalog for {path}")
        edits = read(path)
        base = translations[path.stem]
        unknown = edits.keys() - base.keys()
        if unknown:
            raise ValueError(f"Unknown keys in {path}: {sorted(unknown)}")
        variants[f"informal/{path.stem}"] = {**base, **edits}
    for lang, strings in {**translations, **variants}.items():
        missing = keys.difference(strings)
        if missing:
            raise ValueError(f"{lang} is missing {sorted(missing)}")
        for key, value in strings.items():
            if not value.strip() or re.search(r"[{}]", SLOTS.sub("", value)):
                raise ValueError(f"{lang} invalid translation for {key!r}")
            if Counter(SLOTS.findall(key)) != Counter(SLOTS.findall(value)):
                raise ValueError(f"{lang} wrong placeholders for {key!r}")
            for token in ("Selo", "~/.local/bin", "PATH", "Homebrew"):
                if token in key and token not in value:
                    raise ValueError(f"{lang} missing {token} in {key!r}")
    print(f"Checked {len(keys)} strings in {len(translations)} languages")


def android(out):
    config = ET.Element("locale-config", {"xmlns:android": "http://schemas.android.com/apk/res/android"})
    ET.SubElement(config, "locale", {"android:name": "en"})
    for lang, strings in catalogs(informal=True):
        ET.SubElement(config, "locale", {"android:name": lang})
        tree = ET.parse(ANDROID)
        root = tree.getroot()
        for item in list(root):
            formats = {int(m[1]) - 1: m[0] for m in re.finditer(r"%(\d+)\$[sd]", item.text)}
            key = android_key(item.text)
            if item.get("translatable") == "false" or key not in strings:
                root.remove(item)
                continue
            value = strings[key].replace("'", "\\'").replace('"', '\\"')
            if formats:
                value = SLOTS.sub(lambda m: formats[int(m[1])], value.replace("%", "%%"))
            item.text = value
        suffix = {"zh-Hans": "b+zh+Hans", "pt-BR": "pt-rBR"}.get(lang, lang)
        folder = out / f"values-{suffix}"
        folder.mkdir(parents=True, exist_ok=True)
        tree.write(folder / "strings.xml", encoding="utf-8", xml_declaration=True)

    (out / "xml").mkdir(parents=True, exist_ok=True)
    ET.ElementTree(config).write(out / "xml/locales_config.xml", encoding="utf-8")


def apple(out):
    def write(name, entries):
        def quote(s):
            return json.dumps(s, ensure_ascii=False)
        lines = [f"{quote(k)} = {quote(v)};\n" for k, v in entries.items()]
        (folder / f"{name}.strings").write_text("".join(lines), encoding="utf-8")

    for lang, strings in [("en", {}), *catalogs(informal=True)]:
        folder = out / f"{lang}.lproj"
        folder.mkdir(parents=True, exist_ok=True)
        write("Localizable", strings or {"Selo": "Selo"})
        write("InfoPlist", {key: strings.get(value, value) for key, value in USAGE.items()})
        shortcut = "Send my clipboard with {0}"
        write("AppShortcuts", {shortcut.replace("{0}", "${applicationName}"):
                               strings.get(shortcut, shortcut).replace("{0}", "${applicationName}")})


def linux(out, gnome_only=False):
    # Plasmoids and Shell extensions are linked into the desktop separately.
    def compile_mo(directory, domain, entries):
        target = directory / "locale" / lang / "LC_MESSAGES"
        target.mkdir(parents=True, exist_ok=True)
        def quote(text):
            return json.dumps(text, ensure_ascii=False)

        po = ['msgid ""', 'msgstr ""', '"Content-Type: text/plain; charset=UTF-8\\n"',
              '"Plural-Forms: nplurals=2; plural=n != 1;\\n"']
        for key, value in entries.items():
            po.append("msgid " + quote(key))
            if isinstance(value, tuple):
                plural, one, many = value
                po.extend(["msgid_plural " + quote(plural), "msgstr[0] " + quote(one), "msgstr[1] " + quote(many)])
            else:
                po.append("msgstr " + quote(value))
        subprocess.run(["msgfmt", "-o", target / (domain + ".mo"), "-"],
                       input="\n".join(po) + "\n", encoding="utf-8", check=True)

    def kde(text):
        return SLOTS.sub(lambda m: f"%{int(m[1]) + 1}", text)

    app = out / "selo-app"
    extension = out / "gnome-shell/extensions/selo@fariszr.github.io"
    plasma = out / "plasma/plasmoids/io.github.fariszr.Selo/contents"
    aliases = {"zh-Hans": "zh_CN", "pt-BR": "pt_BR"}
    languages = {aliases.get(tag, tag): strings for tag, strings in catalogs()}
    if "zh_CN" in languages:
        languages["zh_SG"] = languages["zh_CN"]
    for lang, strings in languages.items():
        compile_mo(app, "selo", strings)
        compile_mo(extension, "selo", strings)
        if not gnome_only:
            entries = {kde(k): kde(v) for k, v in strings.items()}
            for noun in ["transfer", "paired device"]:
                key = "%1 " + noun
                entries[key] = (key + "s", entries.get(key, key), entries.pop(key + "s", key + "s"))
            compile_mo(plasma, "plasma_applet_io.github.fariszr.Selo", entries)
    for desktop in ["applications"] if gnome_only else ["applications", "kio/servicemenus"]:
        path = out / desktop / "io.github.fariszr.Selo.desktop"
        if not path.exists():
            continue
        lines = []
        for line in path.read_text(encoding="utf-8").splitlines():
            field, _, key = line.partition("=")
            if re.fullmatch(r"(Name|Comment)\[.+\]", field):
                continue
            lines.append(line)
            if field in ("Name", "Comment"):
                for lang, strings in languages.items():
                    if key in strings:
                        lines.append(f"{field}[{lang}]={strings[key]}")
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "check":
        check()
    elif mode == "gnome":
        linux(Path(sys.argv[2]), gnome_only=True)
    else:
        {"android": android, "apple": apple, "linux": linux}[mode](Path(sys.argv[2]))
