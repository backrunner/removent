package com.alkinum.removent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class LocalizationAndCopyRulesTest {
    private val forbiddenDots = listOf('\u00B7', '\u2022', '\u2219', '\u30FB')
    private val placeholderRegex = Regex("%(?:\\d+\\$)?(?:\\.\\d+)?[sdfox]")

    private fun resolveAppMainDir(): File {
        val candidates = listOf(
            File("src/main"),
            File("app/src/main"),
            File("apps/android/app/src/main"),
        )
        return candidates.firstOrNull { File(it, "res/values/strings.xml").isFile }
            ?: error("Unable to locate Android src/main directory from ${File("").absolutePath}")
    }

    private fun parseStrings(file: File): Map<String, String> {
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
        val nodes = doc.documentElement.getElementsByTagName("string")
        val map = LinkedHashMap<String, String>()
        for (i in 0 until nodes.length) {
            val el = nodes.item(i) as? Element ?: continue
            if (el.getAttribute("translatable") == "false") continue
            val name = el.getAttribute("name")
            if (name.isNotBlank()) {
                map[name] = el.textContent ?: ""
            }
        }
        return map
    }

    @Test
    fun englishAndSimplifiedChineseStringsHaveExactKeyAndPlaceholderParity() {
        val mainDir = resolveAppMainDir()
        val en = parseStrings(File(mainDir, "res/values/strings.xml"))
        val zh = parseStrings(File(mainDir, "res/values-zh-rCN/strings.xml"))

        assertEquals("Missing/extra keys between values and values-zh-rCN", en.keys, zh.keys)

        for ((key, enValue) in en) {
            val zhValue = zh.getValue(key)
            val enPlaceholders = placeholderRegex.findAll(enValue).map { it.value }.sorted().toList()
            val zhPlaceholders = placeholderRegex.findAll(zhValue).map { it.value }.sorted().toList()
            assertEquals("Format placeholders mismatch for key '$key'", enPlaceholders, zhPlaceholders)
        }
    }

    @Test
    fun stringsAndUiKotlinFilesFollowQuietCopyPunctuationRules() {
        val mainDir = resolveAppMainDir()
        val en = parseStrings(File(mainDir, "res/values/strings.xml"))
        val zh = parseStrings(File(mainDir, "res/values-zh-rCN/strings.xml"))

        for ((locale, table) in listOf("values" to en, "values-zh-rCN" to zh)) {
            for ((key, value) in table) {
                for (ch in forbiddenDots + listOf('!', '！')) {
                    assertTrue(
                        "Forbidden character '$ch' found in $locale/$key: $value",
                        !value.contains(ch),
                    )
                }
            }
        }

        val javaDir = File(mainDir, "java")
        val ktFiles = javaDir.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        assertTrue("Expected Kotlin source files under $javaDir", ktFiles.isNotEmpty())
        for (kt in ktFiles) {
            val text = kt.readText()
            for (ch in forbiddenDots + listOf('！')) {
                assertTrue(
                    "Forbidden character '$ch' found in Kotlin file ${kt.name}",
                    !text.contains(ch),
                )
            }
        }
    }
}
