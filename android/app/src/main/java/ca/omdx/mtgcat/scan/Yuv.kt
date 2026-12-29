// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.scan

import android.graphics.Bitmap
import android.graphics.ImageFormat
import android.graphics.Rect
import androidx.camera.core.ImageProxy

/** Convert a YUV_420_888 CameraX frame to a downscaled ARGB bitmap of a crop. */
object Yuv {
    fun cropToBitmap(image: ImageProxy, crop: Rect, maxWidth: Int): Bitmap {
        val srcW = image.width
        val srcH = image.height
        val left = crop.left.coerceIn(0, srcW - 1)
        val top = crop.top.coerceIn(0, srcH - 1)
        val right = crop.right.coerceIn(left + 1, srcW)
        val bottom = crop.bottom.coerceIn(top + 1, srcH)
        val cw = right - left
        val ch = bottom - top
        val scale = if (cw > maxWidth) maxWidth.toFloat() / cw else 1f
        val dw = (cw * scale).toInt().coerceAtLeast(1)
        val dh = (ch * scale).toInt().coerceAtLeast(1)
        val yPlane = image.planes[0]
        val uPlane = image.planes[1]
        val vPlane = image.planes[2]
        val yBuf = yPlane.buffer
        val uBuf = uPlane.buffer
        val vBuf = vPlane.buffer
        val yRow = yPlane.rowStride
        val yPix = yPlane.pixelStride
        val uRow = uPlane.rowStride
        val uPix = uPlane.pixelStride
        val vRow = vPlane.rowStride
        val vPix = vPlane.pixelStride
        val pixels = IntArray(dw * dh)
        for (dy in 0 until dh) {
            val sy = top + (dy / scale).toInt().coerceAtMost(ch - 1)
            for (dx in 0 until dw) {
                val sx = left + (dx / scale).toInt().coerceAtMost(cw - 1)
                val y = (yBuf.get(sy * yRow + sx * yPix).toInt() and 0xff)
                val uvx = sx / 2
                val uvy = sy / 2
                val u = (uBuf.get(uvy * uRow + uvx * uPix).toInt() and 0xff) - 128
                val v = (vBuf.get(uvy * vRow + uvx * vPix).toInt() and 0xff) - 128
                var r = (y + 1.370705f * v).toInt()
                var g = (y - 0.337633f * u - 0.698001f * v).toInt()
                var b = (y + 1.732446f * u).toInt()
                if (r < 0) r = 0 else if (r > 255) r = 255
                if (g < 0) g = 0 else if (g > 255) g = 255
                if (b < 0) b = 0 else if (b > 255) b = 255
                pixels[dy * dw + dx] = (0xff shl 24) or (r shl 16) or (g shl 8) or b
            }
        }
        val bmp = Bitmap.createBitmap(dw, dh, Bitmap.Config.ARGB_8888)
        bmp.setPixels(pixels, 0, dw, 0, 0, dw, dh)
        return bmp
    }

    fun isYuv(image: ImageProxy) = image.format == ImageFormat.YUV_420_888
}
