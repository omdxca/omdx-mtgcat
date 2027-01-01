// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import ca.omdx.mtgcat.MtgcatApp
import ca.omdx.mtgcat.R
import ca.omdx.mtgcat.core.Links
import ca.omdx.mtgcat.core.ScanRecord
import ca.omdx.mtgcat.core.SetResolver
import ca.omdx.mtgcat.core.VoteEvent
import ca.omdx.mtgcat.databinding.ActivityScanBinding
import ca.omdx.mtgcat.scan.CardAnalyzer
import java.util.concurrent.Executors
import android.util.Size

class ScanActivity : AppCompatActivity() {
    private lateinit var binding: ActivityScanBinding
    private val analysisExecutor = Executors.newSingleThreadExecutor()
    private var camera: Camera? = null
    private var analyzer: CardAnalyzer? = null
    private var torchOn = false
    private var session = 1L

    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) startCamera() else Toast.makeText(this, R.string.need_camera, Toast.LENGTH_LONG).show()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityScanBinding.inflate(layoutInflater)
        setContentView(binding.root)
        val app = application as MtgcatApp
        refreshTotals()
        if (app.catalogStore.catalog == null) {
            binding.status.text = getString(R.string.catalog_loading)
            binding.root.postDelayed({
                if (app.catalogStore.catalog == null) {
                    binding.status.text = getString(R.string.need_catalog)
                } else {
                    binding.status.text = ""
                }
            }, 400)
        }
        binding.btnTorch.setOnClickListener { toggleTorch() }
        binding.btnList.setOnClickListener { startActivity(Intent(this, ScanListActivity::class.java)) }
        binding.btnCatalog.setOnClickListener { startActivity(Intent(this, CatalogActivity::class.java)) }
        binding.btnAbout.setOnClickListener { startActivity(Intent(this, AboutActivity::class.java)) }
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            startCamera()
        } else {
            permission.launch(Manifest.permission.CAMERA)
        }
    }

    override fun onResume() {
        super.onResume()
        refreshTotals()
        val app = application as MtgcatApp
        if (app.catalogStore.catalog == null) {
            binding.status.text = getString(R.string.catalog_loading)
        } else {
            binding.status.text = ""
        }
    }

    private fun startCamera() {
        val providerFuture = ProcessCameraProvider.getInstance(this)
        providerFuture.addListener({
            val provider = providerFuture.get()
            val preview = Preview.Builder().build().also {
                it.surfaceProvider = binding.preview.surfaceProvider
            }
            val selector = ResolutionSelector.Builder()
                .setResolutionStrategy(
                    ResolutionStrategy(Size(640, 480), ResolutionStrategy.FALLBACK_RULE_CLOSEST_LOWER_THEN_HIGHER),
                )
                .build()
            val analysis = ImageAnalysis.Builder()
                .setResolutionSelector(selector)
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_YUV_420_888)
                .build()
            val app = application as MtgcatApp
            analyzer?.close()
            analyzer = CardAnalyzer(
                catalogProvider = { app.catalogStore.catalog },
                overlayNorm = { binding.overlay.overlayNorm() },
                onGuess = { g ->
                    runOnUiThread {
                        val label = when {
                            g.name != null && g.votes > 0 -> "${g.name} (${g.votes})"
                            g.titleText.isNotBlank() -> g.titleText.take(40)
                            else -> getString(R.string.align_card)
                        }
                        binding.overlay.status = label
                        binding.overlay.frameColor = if (g.votes > 0) 0xFF7DCEA0.toInt() else 0xFFE0C36A.toInt()
                    }
                },
                onCard = { g, event ->
                    runOnUiThread { handleVote(event, g.collectorText, g.score, g.ocrConf) }
                },
            )
            analysis.setAnalyzer(analysisExecutor, analyzer!!)
            provider.unbindAll()
            camera = provider.bindToLifecycle(this, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            // Continuous autofocus is the CameraX default for Preview + ImageAnalysis.
            camera?.cameraControl?.enableTorch(torchOn)
        }, ContextCompat.getMainExecutor(this))
    }

    private fun handleVote(event: VoteEvent, collector: String, score: Float, ocrConf: Float) {
        val app = application as MtgcatApp
        val catalog = app.catalogStore.catalog ?: return
        val id = when (event) {
            is VoteEvent.Card -> event.id
            is VoteEvent.Corrected -> event.id
        }
        val votes = when (event) {
            is VoteEvent.Card -> event.votes
            is VoteEvent.Corrected -> event.votes
        }
        val setInfo = SetResolver.resolve(id.name, collector, catalog)
        val uri = if (setInfo != null && setInfo.setExact) {
            Links.printUrl(setInfo.set, setInfo.collectorNumber, id.name)
        } else {
            Links.cardPage(catalog, id)
        }
        analysisExecutor.execute {
            val price = app.priceService.lookup(id.name, setInfo, catalog)
            val rec = ScanRecord(
                id = 0,
                name = id.name,
                oracleId = id.oracleId,
                face = id.face,
                score = score.toDouble(),
                ocrConf = ocrConf.toDouble(),
                votes = votes,
                setInfo = setInfo,
                scryfallUri = uri,
                price = price,
                session = session,
                ts = System.currentTimeMillis() / 1000.0,
            )
            runOnUiThread {
                val added = app.scanList.offer(rec, System.currentTimeMillis())
                if (event is VoteEvent.Corrected && added != null) {
                    val last = app.scanList.snapshot().lastOrNull { it.name == event.previous }
                    if (last != null) app.scanList.delete(last.id)
                }
                if (added != null) {
                    session++
                    analyzer?.resetSession()
                    app.persistLibrary()
                    binding.lastCard.text = added.displayName()
                    binding.lastPrice.text = added.price?.text() ?: getString(R.string.no_price)
                    refreshTotals()
                } else {
                    binding.lastCard.text = rec.displayName()
                    binding.lastPrice.text = rec.price?.text() ?: getString(R.string.no_price)
                }
            }
        }
    }

    private fun refreshTotals() {
        val app = application as MtgcatApp
        val n = app.scanList.size()
        val total = app.scanList.runningTotalUsd()
        binding.totals.text = getString(R.string.totals, n, total)
    }

    private fun toggleTorch() {
        torchOn = !torchOn
        camera?.cameraControl?.enableTorch(torchOn)
        binding.btnTorch.text = getString(if (torchOn) R.string.torch_on else R.string.torch_off)
    }

    override fun onDestroy() {
        super.onDestroy()
        analyzer?.close()
        analysisExecutor.shutdown()
    }
}
