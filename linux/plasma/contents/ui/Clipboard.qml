pragma ComponentBehavior: Bound

import QtQuick
import QtQml.Models
import org.kde.plasma.private.clipboard as Klipper

Item {
    id: root
    signal copied(string text)

    // Observe new copies and selections, never replay saved history at login
    // or share the previous item when the user deletes a newer one.
    Klipper.KlipperInterface {}
    Klipper.HistoryModel { id: history }
    DelegateModel {
        id: entries
        model: history
        delegate: Item {}
    }

    function currentText() {
        // Klipper's type role is 2 for text, excluding files and images.
        return entries.items.count && entries.items.get(0).model.type === 2 ? history.currentText : "";
    }

    function changed() {
        root.copied(currentText());
    }

    Connections {
        target: history.sourceModel
        function onRowsInserted(parent, first, last) {
            if (first === 0)
                Qt.callLater(root.changed);
        }
        function onRowsMoved(parent, first, last, destination, row) {
            if (row === 0)
                Qt.callLater(root.changed);
        }
    }
}
