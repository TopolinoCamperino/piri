package io.github.topolinocamperino.piri

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.net.InetAddress
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Contro un vero PIRI in ascolto: PIRI_TEST_PC=127.0.0.1 ./gradlew testDebugUnitTest */
class PcTest {
    @Test fun aWholeSession() {
        val host = System.getenv("PIRI_TEST_PC")
        assumeTrue(host != null)
        val pc = InetAddress.getByName(host)
        Link.side(pc, Protocol.DEVICES) { _, input, answer ->
            assertEquals(Answer.ACCEPTED, answer)
            assertTrue((Down.read(input) as Down.Devices).json.startsWith("["))
        }
        val frames = CountDownLatch(60)
        var size: Sps? = null
        var screens: Down? = null
        lateinit var link: Link
        val ended = CountDownLatch(1)
        link = Link(pc, {}, { m ->
            if (m is Down.Screens) screens = m
            if (m is Down.Video) {
                if (size == null) size = Sps.find(m.data)
                link.send(Up.Ack(m.seq))
                frames.countDown()
            }
        }, { ended.countDown() })
        link.send(Up.Move(1, 2))
        assertTrue(frames.await(15, TimeUnit.SECONDS))
        assertTrue(size!!.width >= 16 && screens != null)
        link.close()
        assertTrue(ended.await(5, TimeUnit.SECONDS))
    }
}
