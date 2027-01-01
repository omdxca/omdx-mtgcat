// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.ui

import android.content.Intent
import android.os.Bundle
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.FileProvider
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import ca.omdx.mtgcat.MtgcatApp
import ca.omdx.mtgcat.R
import ca.omdx.mtgcat.core.ScanRecord
import ca.omdx.mtgcat.databinding.ActivityListBinding
import java.io.File

class ScanListActivity : AppCompatActivity() {
    private lateinit var binding: ActivityListBinding
    private lateinit var adapter: Adapter

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityListBinding.inflate(layoutInflater)
        setContentView(binding.root)
        adapter = Adapter(
            onEdit = { edit(it) },
            onDelete = { rec ->
                (application as MtgcatApp).scanList.delete(rec.id)
                (application as MtgcatApp).persistLibrary()
                reload()
            },
        )
        binding.recycler.layoutManager = LinearLayoutManager(this)
        binding.recycler.adapter = adapter
        binding.btnExport.setOnClickListener { exportYaml() }
        binding.btnSync.setOnClickListener { startActivity(Intent(this, PairActivity::class.java)) }
        reload()
    }

    override fun onResume() {
        super.onResume()
        reload()
    }

    private fun reload() {
        val app = application as MtgcatApp
        adapter.submit(app.scanList.snapshot())
        binding.totals.text = getString(R.string.totals, app.scanList.size(), app.scanList.runningTotalUsd())
    }

    private fun edit(rec: ScanRecord) {
        val input = EditText(this).apply {
            setText(rec.name)
            setSelection(rec.name.length)
        }
        AlertDialog.Builder(this)
            .setTitle(R.string.edit_card)
            .setView(input)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val name = input.text.toString().trim()
                if (name.isNotEmpty()) {
                    (application as MtgcatApp).scanList.update(rec.id) { it.copy(name = name) }
                    (application as MtgcatApp).persistLibrary()
                    reload()
                }
            }
            .setNeutralButton(R.string.edit_qty) { _, _ -> editQty(rec) }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun editQty(rec: ScanRecord) {
        val input = EditText(this).apply {
            setText(rec.quantity.toString())
            inputType = android.text.InputType.TYPE_CLASS_NUMBER
        }
        AlertDialog.Builder(this)
            .setTitle(R.string.edit_qty)
            .setView(input)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val q = input.text.toString().toIntOrNull()?.coerceAtLeast(1) ?: rec.quantity
                (application as MtgcatApp).scanList.update(rec.id) { it.copy(quantity = q) }
                (application as MtgcatApp).persistLibrary()
                reload()
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun exportYaml() {
        val app = application as MtgcatApp
        val yaml = app.scanList.toYaml()
        if (yaml.isBlank()) {
            Toast.makeText(this, R.string.empty_list, Toast.LENGTH_SHORT).show()
            return
        }
        val dir = File(cacheDir, "export").also { it.mkdirs() }
        val file = File(dir, "cards.yaml")
        file.writeText(yaml)
        val uri = FileProvider.getUriForFile(this, "$packageName.files", file)
        val send = Intent(Intent.ACTION_SEND).apply {
            type = "text/yaml"
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_SUBJECT, "cards.yaml")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        startActivity(Intent.createChooser(send, getString(R.string.export_yaml)))
    }

    private class Adapter(
        val onEdit: (ScanRecord) -> Unit,
        val onDelete: (ScanRecord) -> Unit,
    ) : RecyclerView.Adapter<Adapter.VH>() {
        private val items = ArrayList<ScanRecord>()
        fun submit(list: List<ScanRecord>) {
            items.clear()
            items.addAll(list)
            notifyDataSetChanged()
        }

        class VH(v: View) : RecyclerView.ViewHolder(v) {
            val title: TextView = v.findViewById(R.id.rowTitle)
            val detail: TextView = v.findViewById(R.id.rowDetail)
        }

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): VH {
            val v = LayoutInflater.from(parent.context).inflate(R.layout.item_card, parent, false)
            return VH(v)
        }

        override fun getItemCount() = items.size

        override fun onBindViewHolder(holder: VH, position: Int) {
            val rec = items[position]
            holder.title.text = rec.displayName() + if (rec.quantity > 1) "  ×${rec.quantity}" else ""
            holder.detail.text = rec.price?.text() ?: holder.itemView.context.getString(R.string.no_price)
            holder.itemView.setOnClickListener { onEdit(rec) }
            holder.itemView.setOnLongClickListener {
                onDelete(rec)
                true
            }
        }
    }
}
