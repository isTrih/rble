package com.chaozj.rble

import android.content.res.AssetManager
import android.graphics.Typeface
import android.graphics.fonts.Font
import android.graphics.fonts.FontFamily as NativeFamily
import android.graphics.fonts.SystemFonts
import android.icu.lang.UCharacter
import android.icu.lang.UProperty
import android.icu.text.BreakIterator
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.EmojiSupportMatch
import androidx.compose.ui.text.PlatformTextStyle
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation

/** Keep digits, space, # and * in a text face. Toss also contains those code
 * points as components of keycaps. Android supplies CJK and missing glyphs. */
internal class TossFace(assets: AssetManager) {
    private val toss = NativeFamily.Builder(Font.Builder(assets, "TossFaceFontWeb.otf").build()).build()
    val emoji = FontFamily(Typeface.CustomFallbackBuilder(toss).setSystemFallback("sans-serif").build())
    private val fonts by lazy { SystemFonts.getAvailableFonts() }

    fun typography(preference: String?): Typography {
        val (name, fallback) = when (preference) {
            "mono" -> "DroidSansMono" to "monospace"
            "rounded" -> "sans-serif-rounded" to "sans-serif-rounded"
            else -> "Roboto" to "sans-serif"
        }
        fun textFace(prefix: String) = fonts.firstOrNull {
            val file = it.file?.nameWithoutExtension
            (file == prefix || file == "$prefix-Regular") && it.style.weight == 400 && it.style.slant == 0
        }
        val latin = textFace(name) ?: textFace("Roboto")
        val face = if (latin == null) Typeface.create(fallback, Typeface.NORMAL)
            else Typeface.CustomFallbackBuilder(NativeFamily.Builder(latin).build())
                .addCustomFallback(toss).setSystemFallback(fallback).build()
        val family = FontFamily(face)
        // Do not let EmojiCompat replace the chosen COLR face after shaping.
        val platform = PlatformTextStyle(emojiSupportMatch = EmojiSupportMatch.None)
        fun TextStyle.styled() = copy(fontFamily = family, platformStyle = platform)
        return with(Typography()) {
            copy(bodySmall = bodySmall.styled(), bodyMedium = bodyMedium.styled(), bodyLarge = bodyLarge.styled(),
                displaySmall = displaySmall.styled(), displayMedium = displayMedium.styled(), displayLarge = displayLarge.styled(),
                headlineSmall = headlineSmall.styled(), headlineMedium = headlineMedium.styled(), headlineLarge = headlineLarge.styled(),
                titleSmall = titleSmall.styled(), titleMedium = titleMedium.styled(), titleLarge = titleLarge.styled(),
                labelSmall = labelSmall.styled(), labelMedium = labelMedium.styled(), labelLarge = labelLarge.styled())
        }
    }
}

// Apply the face to entire emoji graphemes, never to the surrounding text.
// No replacement characters or images: IME offsets, selection and copy are unchanged.
internal fun AnnotatedString.Builder.appendEmoji(value: AnnotatedString, face: FontFamily) {
    val text = value.text
    val base = length
    append(value)
    if (text.all { it.code < 0x80 }) return
    val iterator = BreakIterator.getCharacterInstance().apply { setText(text) }
    var start = iterator.first()
    while (true) {
        val end = iterator.next()
        if (end == BreakIterator.DONE) break
        val cp = text.codePointAt(start)
        val next = start + Character.charCount(cp)
        val variant = if (next < end) text[next].code else 0
        if (variant != 0xfe0e && (variant == 0xfe0f || UCharacter.hasBinaryProperty(cp, UProperty.EMOJI_PRESENTATION))) {
            addStyle(SpanStyle(fontFamily = face), base + start, base + end)
        }
        start = end
    }
}

@Composable
internal fun emojiInput(): VisualTransformation {
    val face = LocalEmojiFont.current
    return remember(face) {
        VisualTransformation { value ->
            TransformedText(buildAnnotatedString { appendEmoji(value, face) }, OffsetMapping.Identity)
        }
    }
}
