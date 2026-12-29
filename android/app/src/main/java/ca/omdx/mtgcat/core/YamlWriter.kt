// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

package ca.omdx.mtgcat.core

/**
 * YAML output matching mtgcat `--format yaml`: one top-level sequence, each
 * event one `- event: ...` item. Strings YAML could misread are double-quoted.
 */
object YamlWriter {
    fun yamlPlainOk(s: String): Boolean {
        if (s.isEmpty()) return false
        val first = s[0]
        if (!first.isLetter() || first.code >= 128) return false
        if (!s.all { it.isLetterOrDigit() && it.code < 128 || it == ' ' || it == '_' || it == '.' || it == '/' || it == '-' }) {
            return false
        }
        if (s.endsWith(' ') || s.contains("  ")) return false
        return s.lowercase() !in setOf("true", "false", "null", "yes", "no", "on", "off", "y", "n")
    }

    fun yamlScalar(v: Any?): String = when (v) {
        null -> "null"
        is Boolean -> v.toString()
        is Int, is Long -> v.toString()
        is Float -> formatNumber(v.toDouble())
        is Double -> formatNumber(v)
        is String -> if (yamlPlainOk(v)) v else jsonQuote(v)
        else -> jsonQuote(v.toString())
    }

    private fun formatNumber(v: Double): String {
        if (v.isNaN() || v.isInfinite()) return v.toString()
        val r = kotlin.math.round(v * 1000.0) / 1000.0
        return if (r == r.toLong().toDouble() && kotlin.math.abs(r) < 1e15) {
            // keep a decimal for values that were floats in JSON? mtgcat prints serde numbers as-is.
            // Integers stay integers; scores like 0.882 keep their decimals.
            if (v == v.toLong().toDouble() && v % 1.0 == 0.0 && !v.toString().contains('.')) v.toLong().toString()
            else trimFloat(v)
        } else trimFloat(v)
    }

    private fun trimFloat(v: Double): String {
        val s = if (kotlin.math.abs(v) >= 1e7 || (v != 0.0 && kotlin.math.abs(v) < 1e-3)) {
            java.math.BigDecimal.valueOf(v).stripTrailingZeros().toPlainString()
        } else {
            v.toString()
        }
        return if (s.endsWith(".0")) s.dropLast(2) else s
    }

    fun jsonQuote(s: String): String {
        val sb = StringBuilder("\"")
        for (c in s) {
            when (c) {
                '\\' -> sb.append("\\\\")
                '"' -> sb.append("\\\"")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                else -> if (c.code < 0x20) sb.append("\\u%04x".format(c.code)) else sb.append(c)
            }
        }
        sb.append('"')
        return sb.toString()
    }

    fun yamlWrite(v: Any?, indent: Int, out: StringBuilder) {
        val pad = " ".repeat(indent)
        when (v) {
            is Map<*, *> -> {
                for ((k, raw) in v) {
                    val key = yamlScalar(k.toString())
                    val value = raw
                    when (value) {
                        is Map<*, *> -> if (value.isNotEmpty()) {
                            out.append("$pad$key:\n")
                            yamlWrite(value, indent + 2, out)
                        } else out.append("$pad$key: {}\n")
                        is List<*> -> if (value.isNotEmpty()) {
                            out.append("$pad$key:\n")
                            yamlWrite(value, indent, out)
                        } else out.append("$pad$key: []\n")
                        else -> out.append("$pad$key: ${yamlScalar(value)}\n")
                    }
                }
            }
            is List<*> -> {
                for (item in v) {
                    when (item) {
                        is Map<*, *> -> if (item.isNotEmpty()) {
                            val inner = StringBuilder()
                            yamlWrite(item, indent + 2, inner)
                            out.append("$pad- ${inner.substring(indent + 2)}")
                        } else out.append("$pad- {}\n")
                        is List<*> -> out.append("$pad- ${item}\n")
                        else -> out.append("$pad- ${yamlScalar(item)}\n")
                    }
                }
            }
            else -> out.append("$pad${yamlScalar(v)}\n")
        }
    }

    fun yamlItem(fields: Map<String, Any?>): String {
        val sb = StringBuilder()
        yamlWrite(listOf(fields), 0, sb)
        return sb.toString()
    }

    fun writeList(items: List<Map<String, Any?>>): String {
        val sb = StringBuilder()
        for (item in items) sb.append(yamlItem(item))
        return sb.toString()
    }
}
