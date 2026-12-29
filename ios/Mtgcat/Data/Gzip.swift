// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

import Foundation
import zlib

enum GzipError: Error {
    case inflate(String)
}

enum Gzip {
    /// Inflate a gzip file to `dest`, streaming so a 50 MB download does not sit in memory twice.
    static func decompress(from source: URL, to dest: URL) throws {
        let input = try FileHandle(forReadingFrom: source)
        defer { try? input.close() }
        FileManager.default.createFile(atPath: dest.path, contents: nil)
        let output = try FileHandle(forWritingTo: dest)
        defer { try? output.close() }

        var stream = z_stream()
        var status = inflateInit2_(&stream, 15 + 32, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size))
        guard status == Z_OK else { throw GzipError.inflate("inflateInit2 failed (\(status))") }
        defer { inflateEnd(&stream) }

        let inSize = 64 * 1024
        let outSize = 64 * 1024
        var inBuf = [UInt8](repeating: 0, count: inSize)
        var outBuf = [UInt8](repeating: 0, count: outSize)
        var done = false
        while !done {
            let chunk = try input.read(upToCount: inSize) ?? Data()
            if chunk.isEmpty {
                stream.avail_in = 0
            } else {
                chunk.copyBytes(to: &inBuf, count: chunk.count)
                stream.avail_in = uInt(chunk.count)
            }
            try inBuf.withUnsafeMutableBufferPointer { inPtr in
                stream.next_in = inPtr.baseAddress
                repeat {
                    stream.avail_out = uInt(outSize)
                    let written: Int = try outBuf.withUnsafeMutableBufferPointer { outPtr in
                        stream.next_out = outPtr.baseAddress
                        status = zlib.inflate(&stream, Z_NO_FLUSH)
                        if status != Z_OK && status != Z_STREAM_END && status != Z_BUF_ERROR {
                            throw GzipError.inflate("inflate failed (\(status))")
                        }
                        return outSize - Int(stream.avail_out)
                    }
                    if written > 0 {
                        output.write(Data(outBuf.prefix(written)))
                    }
                    if status == Z_STREAM_END {
                        done = true
                        break
                    }
                } while stream.avail_out == 0
            }
            if chunk.isEmpty && status != Z_STREAM_END {
                // No more input and not finished: truncated file.
                if stream.avail_in == 0 && status != Z_OK { break }
                if chunk.isEmpty { break }
            }
        }
    }
}
