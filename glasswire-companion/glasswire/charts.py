"""Graphique à barres empilées (reçu / envoyé), dessiné à la main."""

from PySide6.QtCore import QRectF, Qt
from PySide6.QtGui import QColor, QFont, QPainter, QPen
from PySide6.QtWidgets import QToolTip, QWidget

from .util import fmt_bytes

COLOR_RX = QColor("#3daee9")
COLOR_TX = QColor("#f67400")
COLOR_TEXT = QColor("#8b8b8b")


class BarChart(QWidget):
    def __init__(self, parent=None):
        super().__init__(parent)
        self.setMinimumHeight(260)
        self.setMouseTracking(True)
        self._rows = []
        self._plot = (0, 0, 0, 0)
        self._slot = 0

    def set_rows(self, rows):
        self._rows = list(rows)
        self.update()

    def paintEvent(self, _event):
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)

        left, right, top, bottom = 70, 14, 26, 42
        plot_w = max(self.width() - left - right, 10)
        plot_h = max(self.height() - top - bottom, 10)
        self._plot = (left, top, plot_w, plot_h)

        font = QFont(self.font())
        font.setPointSizeF(max(font.pointSizeF() - 1, 7))
        painter.setFont(font)

        if not self._rows:
            painter.setPen(COLOR_TEXT)
            painter.drawText(self.rect(), Qt.AlignmentFlag.AlignCenter, "Aucune donnée")
            return

        max_total = max((row["rx"] + row["tx"]) for row in self._rows) or 1

        # Grille + graduations
        grid_pen = QPen(QColor(128, 128, 128, 45))
        grid_pen.setWidth(1)
        for step in range(5):
            y = top + plot_h - plot_h * step / 4
            painter.setPen(grid_pen)
            painter.drawLine(left, int(y), left + plot_w, int(y))
            painter.setPen(COLOR_TEXT)
            painter.drawText(
                0, int(y) - 9, left - 10, 18,
                Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter,
                fmt_bytes(max_total * step / 4),
            )

        # Barres empilées (reçu en bas, envoyé au-dessus)
        count = len(self._rows)
        slot = plot_w / count
        self._slot = slot
        bar_w = max(slot * 0.62, 2.0)
        base = top + plot_h
        for index, row in enumerate(self._rows):
            x = left + slot * index + (slot - bar_w) / 2
            total = row["rx"] + row["tx"]
            rx_h = plot_h * row["rx"] / max_total
            total_h = plot_h * total / max_total
            tx_h = max(total_h - rx_h, 0.0)
            if rx_h > 0:
                painter.fillRect(QRectF(x, base - rx_h, bar_w, rx_h), COLOR_RX)
            if tx_h > 0:
                painter.fillRect(QRectF(x, base - rx_h - tx_h, bar_w, tx_h), COLOR_TX)

        # Étiquettes de l'axe X
        painter.setPen(COLOR_TEXT)
        max_labels = max(int(plot_w // 68), 2)
        stride = max(1, (count + max_labels - 1) // max_labels)
        for index, row in enumerate(self._rows):
            if index % stride:
                continue
            x = left + slot * index
            painter.drawText(
                int(x), base + 6, int(slot) + 8, 18,
                Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignTop,
                row["label"],
            )

        # Légende
        painter.setPen(Qt.PenStyle.NoPen)
        legend_y = 4
        painter.setBrush(COLOR_RX)
        painter.drawRect(QRectF(left, legend_y + 4, 10, 10))
        painter.setPen(COLOR_TEXT)
        painter.drawText(left + 16, legend_y, 60, 18, Qt.AlignmentFlag.AlignLeft, "Reçu")
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(COLOR_TX)
        painter.drawRect(QRectF(left + 70, legend_y + 4, 10, 10))
        painter.setPen(COLOR_TEXT)
        painter.drawText(left + 86, legend_y, 70, 18, Qt.AlignmentFlag.AlignLeft, "Envoyé")
        painter.setBrush(Qt.BrushStyle.NoBrush)

    def mouseMoveEvent(self, event):
        left, _top, _w, _h = self._plot
        if not self._rows or self._slot <= 0:
            return
        index = int((event.position().x() - left) // self._slot)
        if 0 <= index < len(self._rows):
            row = self._rows[index]
            QToolTip.showText(
                event.globalPosition().toPoint(),
                f"{row['label']}\nReçu : {fmt_bytes(row['rx'])}\nEnvoyé : {fmt_bytes(row['tx'])}\n"
                f"Total : {fmt_bytes(row['rx'] + row['tx'])}",
                self,
            )
        else:
            QToolTip.hideText()
