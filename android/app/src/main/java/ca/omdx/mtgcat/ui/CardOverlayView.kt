// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.util.AttributeSet
import android.view.View
import ca.omdx.mtgcat.scan.CardAnalyzer

/** Card-framing overlay: MTG cards are 63×88 mm. */
class CardOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {
    private val frame = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 6f
        color = 0xFFE0C36A.toInt()
    }
    private val dim = Paint().apply { color = 0x66000000 }
    private val hint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFE0C36A.toInt()
        textSize = 36f
        textAlign = Paint.Align.CENTER
    }
    var status: String = "Align a card in the frame"
        set(value) {
            field = value
            invalidate()
        }
    var frameColor: Int = 0xFFE0C36A.toInt()
        set(value) {
            field = value
            frame.color = value
            invalidate()
        }

    fun cardRect(): RectF {
        val w = width.toFloat()
        val h = height.toFloat()
        val cardW = w * 0.78f
        val cardH = cardW * 88f / 63f
        val top = ((h - cardH) / 2f).coerceAtLeast(h * 0.08f)
        val left = (w - cardW) / 2f
        return RectF(left, top, left + cardW, top + cardH)
    }

    fun overlayNorm(): CardAnalyzer.RectNorm {
        val r = cardRect()
        val w = width.coerceAtLeast(1).toFloat()
        val h = height.coerceAtLeast(1).toFloat()
        return CardAnalyzer.RectNorm(r.left / w, r.top / h, r.right / w, r.bottom / h)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val r = cardRect()
        canvas.drawRect(0f, 0f, width.toFloat(), r.top, dim)
        canvas.drawRect(0f, r.bottom, width.toFloat(), height.toFloat(), dim)
        canvas.drawRect(0f, r.top, r.left, r.bottom, dim)
        canvas.drawRect(r.right, r.top, width.toFloat(), r.bottom, dim)
        canvas.drawRoundRect(r, 18f, 18f, frame)
        // Title strip guide
        val titleBottom = r.top + r.height() * 0.18f
        canvas.drawLine(r.left, titleBottom, r.right, titleBottom, frame)
        canvas.drawText(status, width / 2f, (r.bottom + 48f).coerceAtMost(height - 16f), hint)
    }
}
