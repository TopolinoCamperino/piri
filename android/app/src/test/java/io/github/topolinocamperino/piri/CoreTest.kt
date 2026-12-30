package io.github.topolinocamperino.piri

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.nio.ByteBuffer
import java.nio.file.Files

private fun hex(s: String) = s.split(' ').map { it.toInt(16).toByte() }.toByteArray()

class ProtocolTest {
    private fun bytes(u: Up) = ByteArrayOutputStream().also(u::write).toByteArray()
    private fun down(s: String) = Down.read(DataInputStream(ByteArrayInputStream(hex(s))))

    /** I byte sono quelli prodotti da src/protocol.rs. */
    @Test fun eventsAreTheOnesThePcReads() {
        assertArrayEquals(hex("01 04 00 00 00 01 00 ff ff"), bytes(Up.Move(1, 65535)))
        assertArrayEquals(hex("02 02 00 00 00 04 01"), bytes(Up.Button(4, true)))
        assertArrayEquals(hex("03 04 00 00 00 88 ff f0 00"), bytes(Up.Wheel(-120, 240)))
        assertArrayEquals(hex("04 04 00 00 00 1d 00 01 00"), bytes(Up.Key(0x1d, true, false)))
        assertArrayEquals(hex("05 00 00 00 00"), bytes(Up.ReleaseAll))
        assertArrayEquals(hex("06 04 00 00 00 ff ff ff ff"), bytes(Up.Ack(-1)))
        assertArrayEquals(hex("09 02 00 00 00 c3 a9"), bytes(Up.Clipboard("é")))
        assertArrayEquals(hex("0a 04 00 00 00 10 04 00 00"), bytes(Up.Layout(0x0410)))
    }

    @Test fun messagesFromThePcAreRead() {
        assertEquals(Down.Reply(Answer.BUSY), down("01 01 00 00 00 02"))
        assertEquals(Down.Screens(3, 1), down("02 02 00 00 00 03 01"))
        val video = down("03 06 00 00 00 07 00 00 00 aa bb") as Down.Video
        assertEquals(7 to 2, video.seq to video.data.remaining())
        assertEquals(Down.Latency(65535), down("05 02 00 00 00 ff ff"))
        assertEquals(Down.ClipboardOffer, down("08 00 00 00 00"))
        assertThrows(IOException::class.java) { down("03 ff ff ff ff 00") }
        assertThrows(IOException::class.java) { down("01 01 00 00 00 63") }
        assertThrows(IOException::class.java) { down("03 02 00 00 00 00 00") }
    }
}

class KeysTest {
    private val sent = ArrayList<Up>()
    private fun typed(layout: Layout, text: String): List<Up> {
        sent.clear()
        Typist(layout) { sent += it }.type(text)
        return sent.toList()
    }
    private fun tap(code: Int, ext: Boolean = false) = listOf(Up.Key(code, ext, true), Up.Key(code, ext, false))
    private fun held(code: Int, ext: Boolean, inside: List<Up>) = listOf(Up.Key(code, ext, true)) + inside + Up.Key(code, ext, false)

    @Test fun charactersUseTheRightKeys() {
        assertEquals(tap(0x1e), typed(Layout.ITALIAN, "a"))
        assertEquals(held(0x2a, false, tap(0x1e)), typed(Layout.ITALIAN, "A"))
        assertEquals(tap(0x28), typed(Layout.ITALIAN, "à"))
        assertEquals(held(0x38, true, tap(0x27)), typed(Layout.ITALIAN, "@"))
        assertEquals(held(0x2a, false, tap(0x03)), typed(Layout.US, "@"))
        assertEquals(tap(0x56), typed(Layout.ITALIAN, "<"))
        assertEquals(tap(0x35), typed(Layout.ITALIAN, "-"))
        assertEquals(tap(0x35), typed(Layout.US, "/"))
        assertEquals(tap(0x1c), typed(Layout.US, "\r\n"))
    }

    @Test fun missingCharactersUseNumpadOrClipboard() {
        // É: Alt+0201
        assertEquals(held(0x38, false, tap(0x52) + tap(0x50) + tap(0x52) + tap(0x4f)), typed(Layout.ITALIAN, "É"))
        val emoji = typed(Layout.ITALIAN, "a🙂b")
        assertEquals(tap(0x1e) + Up.Clipboard("🙂") + held(0x1d, false, tap(0x2f)) + tap(0x30), emoji)
    }

    @Test fun allPrintableAsciiCanBeTyped() {
        for (c in ' '..'~') {
            assertTrue("$c", Layout.US.stroke(c) != null)
            assertFalse("$c", typed(Layout.ITALIAN, "$c").any { it is Up.Clipboard })
        }
    }

    @Test fun correctionsSendOnlyTheDifference() {
        val log = ArrayList<String>()
        val echo = Echo({ log += "-$it" }, { log += it })
        echo.update("cas")
        echo.update("case")
        echo.update("casa ")
        echo.update("casa ")
        echo.update("casa 🙂")
        echo.update("casa 🙃")
        echo.update("")
        assertEquals(listOf("cas", "e", "-1", "a ", "🙂", "-1", "🙃", "-6"), log)
    }

    @Test fun modifiersLastOneKeyOrUntilReleased() {
        sent.clear()
        val hands = Hands(Typist(Layout.ITALIAN) { sent += it }) { sent += it }
        hands.toggle(Keys.CTRL)
        hands.type("C")
        assertEquals("la maiuscola automatica non conta", held(0x1d, false, tap(0x2e)), sent)
        sent.clear()
        hands.type("c")
        assertEquals(tap(0x2e), sent)
        sent.clear()
        repeat(2) { hands.toggle(Keys.ALT) }
        repeat(2) { hands.press(Keys.TAB) }
        hands.toggle(Keys.ALT)
        assertEquals(held(0x38, false, tap(0x0f) + tap(0x0f)), sent)
        assertTrue(hands.idle)
    }

    @Test fun externalKeyboards() {
        assertEquals(Scan(0x1e), Keys.fromLinux(30))
        assertEquals(Keys.RIGHT, Keys.fromLinux(106))
        assertEquals(Keys.ALT_GR, Keys.fromLinux(100))
        assertEquals(Scan(0x57), Keys.function(11))
        assertNull(Keys.fromLinux(200))
    }
}

class ViewportTest {
    private val v = Viewport().apply { resize(1080f, 2000f); picture(1920, 1080) }

    @Test fun startsWholeAndCentered() {
        assertEquals(1080f, v.shownWidth, 0.1f)
        assertEquals((2000 - 607.5f) / 2, v.top, 0.1f)
        assertEquals(0.5f to 0.5f, v.toPicture(540f, 1000f))
        assertEquals(0f to 1f, v.toPicture(-10f, 1999f))
    }

    @Test fun zoomKeepsThePointUnderTheFingers() {
        val before = v.toPicture(300f, 1000f)
        v.zoomBy(3f, 300f, 1000f)
        val after = v.toPicture(300f, 1000f)
        assertEquals(before.first, after.first, 0.001f)
        v.zoomBy(0.01f, 0f, 0f)
        assertEquals(1f, v.zoom, 0f)
        assertEquals(0f, v.left, 0.01f)
    }

    @Test fun theViewFollowsThePointerButNeverLeavesThePicture() {
        v.toggleFill(540f, 1000f)
        assertEquals(2000f, v.shownHeight, 0.5f)
        v.follow(1f, 0.5f)
        assertEquals(1080f, v.left + v.shownWidth, 0.5f)
        v.follow(0f, 0.5f)
        assertEquals(0f, v.left, 0.01f)
        v.toggleFill(0f, 0f)
        assertEquals(1f, v.zoom, 0.001f)
    }
}

class SpsTest {
    @Test fun sizeIsReadIncludingCropping() {
        // Prodotta dal codificatore di PIRI per 1920x1080: 1088 righe meno 8.
        val data = hex("00 00 00 01 67 42 c0 2a 8c 68 07 80 22 7e 59 a8 08 08 08 3c 22 11 a8 00 00 00 01 68 ce 3c 80")
        val sps = Sps.find(ByteBuffer.wrap(data))!!
        assertEquals(1920 to 1080, sps.width to sps.height)
        assertTrue(sps.same(Sps.find(ByteBuffer.wrap(data))))
        assertNull(Sps.find(ByteBuffer.wrap(hex("00 00 00 01 41 9a 00 00 01 67 42"))))
        assertNull(Sps.find(ByteBuffer.wrap(hex("00 00 01 67 42"))))
    }
}

class TransferTest {
    private fun shelf() = Files.createTempDirectory("piri").toFile().let { it to FolderShelf(it) }
    private fun item(name: String, data: ByteArray) = Item(name, data.size.toLong()) { data.inputStream() }

    private fun wire(items: List<Item>) = ByteArrayOutputStream().also {
        Transfer.send(ByteArrayInputStream(byteArrayOf(1)), it, items) { _, _ -> true }
    }.toByteArray()

    private fun receive(wire: ByteArray, to: Shelf, watch: Watch = { _, _ -> true }) =
        Transfer.receive(DataInputStream(ByteArrayInputStream(wire)), ByteArrayOutputStream(), to, watch)

    @Test fun filesArriveIdenticalWithoutOverwriting() {
        val big = ByteArray(300_000) { (it / 7).toByte() }
        val wire = wire(listOf(item("a.b.txt", big), Item("d", 0, null), item("d/è", byteArrayOf(5)), Item("d/vuota", 0, null)))
        val (dir, shelf) = shelf()
        File(dir, "a.b.txt").writeText("già qui")
        File(dir, "d").mkdir()
        assertEquals(2, receive(wire, shelf))
        assertEquals("già qui", File(dir, "a.b.txt").readText())
        assertArrayEquals(big, File(dir, "a.b (2).txt").readBytes())
        assertEquals(5, File(dir, "d (2)/è").readBytes()[0].toInt())
        assertTrue(File(dir, "d (2)/vuota").isDirectory)
        dir.deleteRecursively()
    }

    @Test fun stoppedOrHostileTransfersLeaveNothing() {
        val (dir, shelf) = shelf()
        assertThrows(IOException::class.java) { receive(wire(listOf(item("x", ByteArray(200_000)))), shelf) { d, _ -> d < 100_000 } }
        for (bad in listOf("../x", "/etc/x", "a/../b", "", "a\\b", "mia/x")) {
            assertThrows(bad, IOException::class.java) { receive(wire(listOf(item(bad, ByteArray(1)))), shelf) }
        }
        assertEquals(0, dir.list()!!.size)
        dir.delete()
    }

    @Test fun namesBecomeAcceptableToWindows() {
        for ((from, to) in listOf(
            "foto.jpg" to "foto.jpg", "a:b?.txt" to "a_b_.txt", "con.txt" to "_con.txt", "fine. " to "fine",
            "..." to "file", "COM1" to "_COM1", "console" to "console",
        )) assertEquals(to, Transfer.windowsName(from))
        val long = Transfer.windowsName("x".repeat(400) + ".jpeg")
        assertTrue(long.length <= 200 && long.endsWith(".jpeg"))
        Transfer.windowsName("🙂".repeat(300) + ".a").toByteArray()
    }
}

class DibTest {
    @Test fun picturesHaveTheShapeWindowsExpects() {
        val out = ByteArrayOutputStream()
        Dib.write(out, 3, 2) { y, row -> row.fill(if (y == 0) 0xff112233.toInt() else 0) }
        val b = out.toByteArray()
        assertEquals(Dib.size(3, 2), b.size.toLong())
        assertEquals("prima la riga in basso, trasparente, quindi bianca", -1, b[40].toInt())
        assertArrayEquals(hex("33 22 11"), b.copyOfRange(52, 55))
        assertEquals(54, Dib.fileHeader(b, b.size.toLong())[10].toInt())
        val bmp = ByteArrayOutputStream().also { Dib.toBmp(b.inputStream(), b.size.toLong(), it) }.toByteArray()
        assertArrayEquals(b, bmp.drop(14).toByteArray())
    }
}

class NetworkTest {
    @Test fun onlyTailscaleAddressesAreAccepted() {
        for ((ip, ok) in listOf(
            "100.64.0.1" to true, "100.127.255.255" to true, "100.128.0.1" to false, "100.63.0.1" to false,
            "192.168.1.5" to false, "fd7a:115c:a1e0::5" to true, "fd7a:115c:a1e1::5" to false,
        )) assertEquals(ip, ok, Tailnet.owns(InetAddress.getByName(ip)))
    }

    @Test fun theListComesFromAnyPcThatAnswers() {
        val casa = Pc("n1", "casa", "100.64.0.1", true)
        val ufficio = Pc("n2", "ufficio", "100.64.0.2", false)
        val byHand = Pc("", "100.64.0.1", "100.64.0.1", true, true)
        val old = Pc("", "vecchio", "100.64.0.9")
        val gone = Pc("n7", "sparito", "100.64.0.7")
        val merged = Pcs.merge(
            listOf(byHand, old, gone),
            mapOf("100.64.0.1" to Pcs.Reply(true, listOf(casa, ufficio)), "100.64.0.9" to Pcs.Reply(true, null)),
        )
        assertEquals(listOf("casa", "vecchio", "ufficio"), merged.map { it.name })
        assertEquals(listOf(true, true, false), merged.map { it.alive })
        // Se nessuno risponde l'elenco resta, spento.
        val alone = Pcs.merge(merged, emptyMap())
        assertEquals(3, alone.size)
        assertTrue(alone.none { it.alive || it.online })
    }

    @Test fun onlyLaterVersionsCount() {
        assertTrue(Updates.newer("0.10.0", "0.9.9"))
        for (v in listOf("0.5.0", "0.4.9", "0.6", "x.y.z", "")) assertFalse(v, Updates.newer(v, "0.5.0"))
    }
}
