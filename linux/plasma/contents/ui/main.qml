pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kquickcontrolsaddons as KQuickControlsAddons
import org.kde.plasma.components as PC
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.extras as PlasmaExtras
import org.kde.plasma.plasmoid
import org.kde.plasma.plasma5support as Plasma5Support

PlasmoidItem {
    id: root

    Plasmoid.status: selo.transfers.count ? PlasmaCore.Types.ActiveStatus : PlasmaCore.Types.PassiveStatus
    toolTipMainText: "Selo"
    toolTipSubText: selo.transfers.count
        ? i18np("%1 transfer", "%1 transfers", selo.transfers.count)
        : i18np("%1 paired device", "%1 paired devices", selo.devices.length)
    hideOnWindowDeactivate: !picker.visible

    Selo { id: selo }

    function transferDetail(t) {
        if (t.phase === "waiting")
            return i18n("Will resume automatically");
        if (t.phase !== "active" || !t.bytesPerSecond || !t.secondsRemaining)
            return "";
        const minutes = Math.floor(t.secondsRemaining / 60);
        const pad = n => String(n).padStart(2, "0");
        const prefix = minutes < 60 ? minutes : Math.floor(minutes / 60) + ":" + pad(minutes % 60);
        return i18n("%1/s · %2 remaining", Qt.locale().formattedDataSize(t.bytesPerSecond, 1, Locale.DataSizeSIFormat),
            prefix + ":" + pad(t.secondsRemaining % 60));
    }

    // A change to Klipper's private model must not disable file transfers.
    Loader {
        id: history
        active: selo.syncClipboard
        source: "Clipboard.qml"
        onStatusChanged: if (status === Loader.Error) selo.error = i18n("Clipboard sync is unavailable")
    }
    Connections {
        target: history.item
        function onCopied(text) { selo.copied(text); }
    }

    KQuickControlsAddons.Clipboard { id: clipboard }

    function sendClipboard(id) {
        const formats = clipboard.formats;
        const shareable = !formats.includes("text/uri-list") && !formats.includes("x-kde-passwordManagerHint");
        const plain = formats.some(format => format.startsWith("text/plain"));
        const text = shareable && plain ? clipboard.contentFormat("text/plain") : "";
        const image = shareable && (formats.includes("image/png") || formats.includes("image/jpeg"));
        if (!text && !image) {
            selo.error = i18n("Clipboard has nothing to share");
            return;
        }
        selo.error = "";
        const ids = id ? [id] : selo.devices.map(d => d.id);
        // Browsers add the address of a copied picture.
        const address = /^(https?|file|data):\S*$/.test(text.trim());
        const takesText = (id && selo.takes(id, "text")) || ids.some(peer => selo.takes(peer, "clipboard"));
        if (image && (!text || !takesText || address) && ids.some(peer => selo.takes(peer, "clipboard_image"))) {
            selo.call("SendCopiedImage", "(as)", [id ? [id] : []]);
            return;
        }
        if (!text || !takesText) {
            selo.error = i18n("Could not send clipboard");
            return;
        }
        if (id && selo.takes(id, "text"))
            selo.call("SendText", "(ss)", [id, text]);
        else if (id)
            selo.call("PushClipboardTo", "(ass)", [[id], text]);
        else
            selo.call("PushClipboard", "(sb)", [text, true]);
    }

    // Keep the selected IDs if connectivity changes while the chooser is open.
    FileDialog {
        id: picker
        property var recipients: []
        fileMode: FileDialog.OpenFiles
        acceptLabel: i18n("Send")
        onAccepted: selo.send(recipients, selectedFiles)
    }

    function choose(ids, name) {
        picker.recipients = ids;
        picker.title = i18n("Send to %1", name);
        picker.open();
    }

    Plasma5Support.DataSource {
        id: launcher
        engine: "executable"
        onNewData: (source, data) => {
            disconnectSource(source);
            if (data["exit code"] !== 0)
                selo.error = i18n("Could not open Selo");
        }
    }

    function openApp(pair) {
        launcher.connectSource(pair ? "flatpak run io.github.fariszr.Selo --pair" : "flatpak run io.github.fariszr.Selo");
        root.expanded = false;
    }

    fullRepresentation: PlasmaExtras.Representation {
        implicitWidth: Kirigami.Units.gridUnit * 20
        implicitHeight: Kirigami.Units.gridUnit * 19
        Layout.minimumWidth: Kirigami.Units.gridUnit * 16
        Layout.minimumHeight: Kirigami.Units.gridUnit * 10
        Layout.preferredWidth: implicitWidth
        Layout.preferredHeight: implicitHeight

        header: PlasmaExtras.PlasmoidHeading {
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: Kirigami.Units.largeSpacing
                anchors.rightMargin: Kirigami.Units.smallSpacing
                PlasmaExtras.Heading {
                    Layout.fillWidth: true
                    level: 2
                    text: i18n("Devices")
                }
                PC.ToolButton {
                    icon.name: "list-add"
                    text: i18n("Add device")
                    onClicked: root.openApp(true)
                }
            }
        }

        contentItem: PC.ScrollView {
            id: scroll
            contentWidth: availableWidth
            PC.ScrollBar.horizontal.policy: PC.ScrollBar.AlwaysOff
            leftPadding: Kirigami.Units.largeSpacing
            rightPadding: Kirigami.Units.largeSpacing + (PC.ScrollBar.vertical.visible ? PC.ScrollBar.vertical.width : 0)
            topPadding: Kirigami.Units.smallSpacing

            ColumnLayout {
                width: scroll.availableWidth
                spacing: Kirigami.Units.smallSpacing

                Kirigami.InlineMessage {
                    Layout.fillWidth: true
                    visible: selo.error !== ""
                    type: Kirigami.MessageType.Error
                    text: selo.error
                    showCloseButton: true
                    onVisibleChanged: if (!visible) selo.error = ""
                }

                PC.Label {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    padding: Kirigami.Units.largeSpacing
                    visible: !selo.devices.length
                    text: selo.online ? i18n("No paired devices") : i18n("Background service is off")
                }

                Repeater {
                    model: selo.devices
                    delegate: RowLayout {
                        id: row
                        required property var modelData
                        readonly property var battery: modelData.connected ? selo.batteries[modelData.id] : undefined
                        // Plasma wraps the byte.
                        readonly property int percent: battery ? battery[0].value : 0
                        readonly property bool charging: battery ? battery[1] : false
                        readonly property var ring: selo.rings[modelData.id]
                        readonly property double seen: Number(selo.lastSeen[modelData.id] ?? 0)
                        readonly property string lastSeen: !modelData.connected && seen > 0
                            ? i18n("Last seen %1", new Date(seen).toLocaleString(Qt.locale(), Locale.ShortFormat)) : ""
                        Layout.fillWidth: true
                        PC.ItemDelegate {
                            Layout.fillWidth: true
                            enabled: selo.takes(row.modelData.id, "file")
                            highlighted: drop.containsDrag
                            onClicked: root.choose([row.modelData.id], row.modelData.name)
                            Accessible.name: i18n("Send files to %1", row.modelData.name)
                            Accessible.description: !row.modelData.connected ? row.lastSeen
                                : !row.battery ? i18n("Connected")
                                : row.charging ? i18n("Connected, battery %1%, charging", row.percent)
                                : i18n("Connected, battery %1%", row.percent)
                            contentItem: RowLayout {
                                Kirigami.Icon {
                                    source: ({"phone": "smartphone", "tablet": "tablet", "laptop": "computer-laptop"})[row.modelData.kind] || "computer"
                                    implicitWidth: Kirigami.Units.iconSizes.medium
                                    implicitHeight: implicitWidth
                                }
                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 0
                                    PC.Label {
                                        Layout.fillWidth: true
                                        text: row.modelData.name
                                        textFormat: Text.PlainText
                                        elide: Text.ElideRight
                                    }
                                    PlasmaExtras.DescriptiveLabel {
                                        Layout.fillWidth: true
                                        visible: text !== ""
                                        text: row.lastSeen
                                        wrapMode: Text.Wrap
                                    }
                                }
                                PlasmaExtras.DescriptiveLabel {
                                    visible: text !== ""
                                    text: row.ring?.note || (row.modelData.connected ? i18n("Connected") : "")
                                }
                                Kirigami.Icon {
                                    visible: !!row.battery
                                    source: "battery-" + String(Math.floor(row.percent / 10) * 10).padStart(3, "0")
                                        + (row.charging ? "-charging" : "")
                                    implicitWidth: Kirigami.Units.iconSizes.smallMedium
                                    implicitHeight: implicitWidth
                                }
                                PlasmaExtras.DescriptiveLabel {
                                    visible: !!row.battery
                                    text: i18n("%1%", row.percent)
                                }
                            }
                            DropArea {
                                id: drop
                                anchors.fill: parent
                                keys: ["text/uri-list"]
                                onDropped: event => {
                                    selo.send([row.modelData.id], event.urls);
                                    event.accept(Qt.CopyAction);
                                }
                            }
                        }
                        PC.ToolButton {
                            icon.name: "edit-paste"
                            visible: ["text", "clipboard", "clipboard_image"].some(name => selo.takes(row.modelData.id, name))
                            text: i18n("Send clipboard to %1", row.modelData.name)
                            display: PC.ToolButton.IconOnly
                            PC.ToolTip.text: text
                            PC.ToolTip.visible: hovered || activeFocus
                            onClicked: root.sendClipboard(row.modelData.id)
                        }
                        PC.ToolButton {
                            visible: row.ring !== undefined && row.modelData.receives.includes("ring")
                            icon.name: row.ring?.on ? "media-playback-stop" : "notifications"
                            text: row.ring?.on ? i18n("Stop ringing %1", row.modelData.name) : i18n("Ring %1", row.modelData.name)
                            display: PC.ToolButton.IconOnly
                            PC.ToolTip.text: text
                            PC.ToolTip.visible: hovered || activeFocus
                            onClicked: selo.call("Ring", "(sb)", [row.modelData.id, !row.ring?.on])
                        }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    visible: selo.devices.length > 1
                    PC.ItemDelegate {
                        Layout.fillWidth: true
                        icon.name: "document-send"
                        text: i18n("Send to all")
                        enabled: selo.fileTargets.length > 1
                        onClicked: root.choose(selo.fileTargets, i18n("all devices"))
                    }
                    PC.ToolButton {
                        icon.name: "edit-paste"
                        visible: selo.devices.some(d => d.receives.includes("clipboard") || d.receives.includes("clipboard_image"))
                        text: i18n("Send clipboard to all devices")
                        display: PC.ToolButton.IconOnly
                        PC.ToolTip.text: text
                        PC.ToolTip.visible: hovered || activeFocus
                        onClicked: root.sendClipboard("")
                    }
                }

                PlasmaExtras.Heading {
                    visible: selo.transfers.count > 0
                    Layout.topMargin: Kirigami.Units.largeSpacing
                    level: 3
                    text: i18n("Transfers")
                }
                Repeater {
                    model: selo.transfers
                    delegate: RowLayout {
                        id: job
                        Layout.bottomMargin: Kirigami.Units.smallSpacing
                        required property var model
                        Layout.fillWidth: true
                        ColumnLayout {
                            Layout.fillWidth: true
                            PC.Label {
                                Layout.fillWidth: true
                                text: job.model.title
                                font.weight: Font.Medium
                                textFormat: Text.PlainText
                                elide: Text.ElideMiddle
                            }
                            PlasmaExtras.DescriptiveLabel {
                                Layout.fillWidth: true
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                text: job.model.phase === "waiting" ? i18n("Waiting for %1", job.model.device)
                                    : job.model.phase === "connecting" ? i18n("Connecting to %1", job.model.device)
                                    : job.model.incoming ? i18n("From %1", job.model.device) : i18n("To %1", job.model.device)
                            }
                            PlasmaExtras.DescriptiveLabel {
                                Layout.fillWidth: true
                                visible: text !== ""
                                text: root.transferDetail(job.model)
                                wrapMode: Text.Wrap
                            }
                            PC.ProgressBar {
                                Layout.fillWidth: true
                                visible: job.model.phase === "active"
                                indeterminate: !job.model.total
                                value: job.model.total ? job.model.done / job.model.total : 0
                            }
                        }
                        PC.ToolButton {
                            icon.name: "dialog-cancel"
                            text: i18n("Cancel transfer")
                            display: PC.ToolButton.IconOnly
                            PC.ToolTip.text: text
                            PC.ToolTip.visible: hovered || activeFocus
                            onClicked: selo.call("Cancel", "(s)", [job.model.transferId])
                        }
                    }
                }
            }
        }

        footer: PlasmaExtras.PlasmoidHeading {
            topPadding: Kirigami.Units.smallSpacing
            bottomPadding: Kirigami.Units.smallSpacing
            PC.Button {
                anchors.centerIn: parent
                text: i18n("Open Selo")
                icon.name: "window-new"
                onClicked: root.openApp(false)
            }
        }
    }
}
