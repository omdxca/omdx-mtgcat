// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.ui

import android.os.Bundle
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import ca.omdx.mtgcat.MtgcatApp
import ca.omdx.mtgcat.R
import ca.omdx.mtgcat.data.SyncClient
import ca.omdx.mtgcat.databinding.ActivityPairBinding
import java.util.concurrent.Executors

class PairActivity : AppCompatActivity() {
    private lateinit var binding: ActivityPairBinding
    private val io = Executors.newSingleThreadExecutor()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityPairBinding.inflate(layoutInflater)
        setContentView(binding.root)
        val app = application as MtgcatApp
        app.pairingStore.load()?.let {
            binding.host.setText(it.host)
            binding.fingerprint.setText(it.fingerprint)
            binding.status.text = getString(R.string.paired_as, it.host, it.fingerprint)
        }
        binding.btnPair.setOnClickListener { pair() }
        binding.btnSync.setOnClickListener { sync() }
    }

    private fun pair() {
        val host = binding.host.text.toString().trim()
            .removePrefix("https://").removePrefix("http://").substringBefore("/").substringBefore(":")
        if (host.isEmpty()) {
            Toast.makeText(this, R.string.need_host, Toast.LENGTH_SHORT).show()
            return
        }
        val expected = binding.fingerprint.text.toString().trim().ifEmpty { null }
        binding.status.text = getString(R.string.pairing)
        io.execute {
            try {
                val p = SyncClient.pair(host, expected)
                (application as MtgcatApp).pairingStore.save(p)
                runOnUiThread {
                    binding.fingerprint.setText(p.fingerprint)
                    binding.status.text = getString(R.string.paired_as, p.host, p.fingerprint)
                }
            } catch (e: Exception) {
                runOnUiThread { binding.status.text = e.message }
            }
        }
    }

    private fun sync() {
        val app = application as MtgcatApp
        val pairing = app.pairingStore.load()
        if (pairing == null) {
            Toast.makeText(this, R.string.pair_first, Toast.LENGTH_SHORT).show()
            return
        }
        val yaml = app.libraryStore.yaml()
        binding.status.text = getString(R.string.syncing)
        io.execute {
            try {
                val body = SyncClient.uploadLibrary(pairing, yaml)
                runOnUiThread { binding.status.text = body }
            } catch (e: Exception) {
                runOnUiThread { binding.status.text = e.message }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        io.shutdown()
    }
}
