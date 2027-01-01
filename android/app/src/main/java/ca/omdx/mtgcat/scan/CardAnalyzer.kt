// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.scan

import android.graphics.Bitmap
import android.graphics.Rect
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import ca.omdx.mtgcat.core.Catalog
import ca.omdx.mtgcat.core.Matcher
import ca.omdx.mtgcat.core.SetResolver
import ca.omdx.mtgcat.core.Voter
import ca.omdx.mtgcat.core.isConfident
import ca.omdx.mtgcat.core.isStrong
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.latin.TextRecognizerOptions
import java.util.concurrent.atomic.AtomicBoolean

data class AnalyzeGuess(
    val titleText: String,
    val collectorText: String,
    val name: String?,
    val score: Float,
    val ocrConf: Float,
    val votes: Int,
    val setLabel: String?,
)

/**
 * Light frame pipeline for a slow phone:
 * - KEEP_ONLY_LATEST (no queued frames)
 * - throttle to ~2.5 analyses / second
 * - crop the card overlay, downscale, OCR only the title strip (and collector line less often)
 */
class CardAnalyzer(
    private val catalogProvider: () -> Catalog?,
    private val overlayNorm: () -> RectNorm,
    private val onGuess: (AnalyzeGuess) -> Unit,
    private val onCard: (AnalyzeGuess, ca.omdx.mtgcat.core.VoteEvent) -> Unit,
) : ImageAnalysis.Analyzer {
    data class RectNorm(val left: Float, val top: Float, val right: Float, val bottom: Float)

    private val recognizer = TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS)
    private val busy = AtomicBoolean(false)
    private var lastMs = 0L
    private val voter = Voter()
    private var lastName: String? = null
    private var absentSince = 0L
    private val minIntervalMs = 400L

    override fun analyze(image: ImageProxy) {
        val now = System.currentTimeMillis()
        if (now - lastMs < minIntervalMs || !busy.compareAndSet(false, true)) {
            image.close()
            return
        }
        lastMs = now
        val catalog = catalogProvider()
        if (catalog == null || catalog.len() == 0) {
            busy.set(false)
            image.close()
            return
        }
        try {
            val n = overlayNorm()
            val crop = Rect(
                (n.left * image.width).toInt(),
                (n.top * image.height).toInt(),
                (n.right * image.width).toInt(),
                (n.bottom * image.height).toInt(),
            )
            val card = Yuv.cropToBitmap(image, crop, 360)
            image.close()
            val titleH = (card.height * 0.20f).toInt().coerceAtLeast(16)
            val title = Bitmap.createBitmap(card, 0, 0, card.width, titleH)
            val imageTitle = InputImage.fromBitmap(title, 0)
            recognizer.process(imageTitle)
                .addOnSuccessListener { text ->
                    val titleText = text.textBlocks.joinToString(" ") { it.text }.replace('\n', ' ')
                    val ocrConf = 80f
                    val match = Matcher.bestMatches(catalog, titleText)
                    val name = match.best?.id?.name
                    val confident = isConfident(ocrConf, match)
                    if (!confident || name == null) {
                        if (absentSince == 0L) absentSince = now
                        if (now - absentSince > 1500) {
                            voter.reset()
                            lastName = null
                        }
                        onGuess(AnalyzeGuess(titleText, "", match.best?.id?.name, match.score(), ocrConf, 0, null))
                        title.recycle()
                        card.recycle()
                        busy.set(false)
                        return@addOnSuccessListener
                    }
                    absentSince = 0L
                    val event = voter.observeRead(match.best!!.id, isStrong(match))
                    val votes = voter.leader()?.second ?: 0
                    // Collector line only when we already have a leading name: cheaper.
                    val needSet = voter.leader() != null
                    if (!needSet) {
                        val guess = AnalyzeGuess(titleText, "", name, match.score(), ocrConf, votes, null)
                        onGuess(guess)
                        if (event != null) onCard(guess, event)
                        title.recycle()
                        card.recycle()
                        busy.set(false)
                        return@addOnSuccessListener
                    }
                    val botTop = (card.height * 0.86f).toInt()
                    val botH = (card.height - botTop).coerceAtLeast(8)
                    val bottom = Bitmap.createBitmap(card, 0, botTop, card.width, botH)
                    recognizer.process(InputImage.fromBitmap(bottom, 0))
                        .addOnSuccessListener { bot ->
                            val collector = bot.text.replace('\n', ' ')
                            val setInfo = SetResolver.resolve(name, collector, catalog)
                            val guess = AnalyzeGuess(
                                titleText, collector, name, match.score(), ocrConf, votes, setInfo?.suffix(),
                            )
                            onGuess(guess)
                            if (event != null) onCard(guess.copy(setLabel = setInfo?.suffix()), event)
                            lastName = name
                        }
                        .addOnCompleteListener {
                            bottom.recycle()
                            title.recycle()
                            card.recycle()
                            busy.set(false)
                        }
                }
                .addOnFailureListener {
                    title.recycle()
                    card.recycle()
                    busy.set(false)
                }
        } catch (_: Exception) {
            try {
                image.close()
            } catch (_: Exception) {
            }
            busy.set(false)
        }
    }

    fun resetSession() {
        voter.reset()
        lastName = null
    }

    fun close() {
        recognizer.close()
    }
}
