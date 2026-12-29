// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.ui

import android.os.Bundle
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import ca.omdx.mtgcat.MtgcatApp
import ca.omdx.mtgcat.R
import ca.omdx.mtgcat.data.CatalogStore
import ca.omdx.mtgcat.databinding.ActivityCatalogBinding
import java.util.concurrent.Executors

class CatalogActivity : AppCompatActivity() {
    private lateinit var binding: ActivityCatalogBinding
    private val io = Executors.newSingleThreadExecutor()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityCatalogBinding.inflate(layoutInflater)
        setContentView(binding.root)
        showStatus()
        binding.btnUpdate.setOnClickListener { runUpdate(force = true) }
        binding.btnUpdateIfStale.setOnClickListener { runUpdate(force = false) }
    }

    private fun showStatus() {
        val app = application as MtgcatApp
        val meta = app.catalogStore.meta ?: app.catalogStore.readMeta()
        binding.status.text = if (meta == null) {
            getString(R.string.catalog_missing)
        } else {
            getString(R.string.catalog_status, meta.nameCount, meta.printCount, meta.snapshotDate, meta.sourceUpdatedAt)
        }
    }

    private fun runUpdate(force: Boolean) {
        binding.btnUpdate.isEnabled = false
        binding.btnUpdateIfStale.isEnabled = false
        binding.progress.text = getString(R.string.catalog_working)
        val app = application as MtgcatApp
        io.execute {
            try {
                app.catalogStore.update(force, CatalogStore.Progress { stage, _, _ ->
                    runOnUiThread { binding.progress.text = stage }
                })
                runOnUiThread {
                    showStatus()
                    binding.progress.text = getString(R.string.catalog_done)
                    binding.btnUpdate.isEnabled = true
                    binding.btnUpdateIfStale.isEnabled = true
                }
            } catch (e: Exception) {
                runOnUiThread {
                    binding.progress.text = e.message ?: "update failed"
                    Toast.makeText(this, e.message ?: "update failed", Toast.LENGTH_LONG).show()
                    binding.btnUpdate.isEnabled = true
                    binding.btnUpdateIfStale.isEnabled = true
                }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        io.shutdown()
    }
}
