# Translating Selo

The apps follow the system language. Android 13 and later also offer a language
picker in the app’s system settings. English is the fallback for missing strings.

Edit the [catalogs](../locales) to change a translation. Each JSON file uses
a language tag as its name and the English wording as its keys. The same entry
can appear on several platforms.

German uses **Sie** on Windows and Linux and **du** on Android, iOS and
macOS. Keep shared labels and formal wording in [de.json](../locales/de.json).
Put only the lines that need informal wording in
[informal/de.json](../locales/informal/de.json). Both versions use the same
English keys. Prefer short actions like „Gerät koppeln“ on buttons.

In Arabic, use إقران جهاز جديد to pair a new device and إلغاء الإقران to
unpair it. A paired device (جهاز مقترن) can be offline. Use متصل for a
device that is currently connected.

## Wording

Write what an app in that language would say. Do not follow the English word
for word. If a sentence sounds odd when read aloud, start again from what it
tells the user. Some English phrases never survive a literal translation:

- “Join your network” means the device becomes one of your devices.
- “Send to all” needs its noun: to all devices.
- “Mirror notifications” means showing them on your other devices.
- “Ring” means making a lost device play a sound.
- “Marked sensitive” is Android’s label for confidential clipboard content.

Use the names the operating system uses for its own settings, such as Quick
Settings, Accessibility and Login Items. Keep these terms the same throughout:

| Language | Address | Pair | Transfer | One-time code | Relay |
| --- | --- | --- | --- | --- | --- |
| Arabic | imperative | إقران | نقل | رمز لمرة واحدة | خادم ترحيل |
| Chinese | 你 | 配对 | 传输 | 一次性二维码 | 中继服务器 |
| Dutch | je | koppelen | overdracht | eenmalige code | relayserver |
| French | vous | associer | transfert | code à usage unique | relais |
| German | Sie or du | koppeln | Übertragung | Einmalcode | Relay |
| Hindi | आप | पेयर करना | ट्रांसफ़र | एक बार वाला कोड | रिले सर्वर |
| Italian | tu | abbinare | trasferimento | codice monouso | server relay |
| Japanese | です・ます | ペアリング | 転送 | 1 回限りのコード | 中継サーバー |
| Korean | -하세요 | 페어링 | 전송 | 일회용 코드 | 중계 서버 |
| Portuguese (Brazil) | você | parear | transferência | código de uso único | servidor de retransmissão |
| Russian | вы | сопряжение | передача | одноразовый код | ретранслятор |
| Spanish | tú | vincular | transferencia | código de un solo uso | servidor de retransmisión |

Some strings are inserted into others. “all devices” goes into
`Sending to {0}`, and “transfer” into `Cancel {0}`. Read the finished sentence
as well as its parts.

- Keep the numbered placeholders. You can move them to suit the sentence.
  In `Send to {0}`, the app supplies the device name.
- Leave Selo, URLs, paths and command names intact.
- Use short, sentence-case labels. Check narrow screens and right-to-left
  layouts with long device names.
- When a count needs different endings, a label followed by the number often
  works for every count. Preserve separate singular and plural keys where used.

Run `python3 locales/build.py check` from the repository root. This checks the
Android defaults and Apple permission strings, compares the catalogs, and
validates duplicate keys, empty values and placeholders.

## Adding a language

Copy an existing catalog to a new language tag, translate the values and
register the file in [the Linux daemon](../crates/selo/src/i18n.rs). For a tag
with a region or script, check the resource qualifiers in
[build.py](../locales/build.py) and the locale selection in
[Windows](../windows/app/Strings.cs) and the daemon.

Android, iOS and macOS builds use Python 3 to generate native resources.
Android uses the English strings in `res/values/strings.xml`. Its first
formatted argument, such as `%1$s` or `%1$d`, corresponds to `{0}` in JSON.
SwiftUI looks up literal labels directly. Use `localized` for computed labels
and notifications. Windows embeds the catalogs and uses `Tr` in C# and
`local:Translate` in XAML.

Linux builds use Python 3 and gettext’s `msgfmt` to install the desktop and
extension catalogs. Use `tr` in JavaScript, gettext in Nautilus and `i18n` in
Plasma. To try a language on an installed desktop app, quit the app and run
`LANGUAGE=de selo-app` in a UTF-8 desktop session. The host daemon selects its
language when it starts.
