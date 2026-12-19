package com.chaozj.rble

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.*
import org.junit.Test

class EditorTest {
    @Test fun formatAndQuotePreserveUtf16AndSelection() {
        val before = TextFieldValue("🎮测试\n内容", TextRange(4, 2))
        val bold = before.format("**")
        assertEquals("🎮**测试**\n内容", bold.text)
        assertEquals(TextRange(4, 6), bold.selection)
        assertEquals("> 🎮测试\n> 内容", before.copy(selection = TextRange(2, 7)).quoteLines().text)
        val italic = TextFieldValue("中文", TextRange(2)).format("*")
        assertEquals("中文**", italic.text)
        assertEquals(TextRange(3), italic.selection)
    }

    @Test fun candidatesOnlyFollowTheCaret() {
        fun index(value: String) = TextFieldValue(value, TextRange(value.length)).mentionAtCursor()
        assertEquals(2, index("联系@小"))
        assertEquals(0, index("@"))
        assertNull(index("a@b"))
        assertNull(index("@小 明"))
        assertNull(index("@小明\u2063"))
        assertNull(index("@{member:5}"))
        assertNull(TextFieldValue("a @b", TextRange(1, 4)).mentionAtCursor())
    }

    @Test fun duplicatesKeepIdentitiesAndTypedTextStaysPlain() {
        val draft = ChatEditor()
        val a = draft.bind("同名", "@{member:12}")
        val b = draft.bind("同名", "@{member:24}")
        assertNotEquals(a, b)
        draft.text.value = "$b @同名 $a"
        assertEquals("@{member:24} @同名 @{member:12}", draft.wire())
        draft.submitted(true)
        draft.text.value = a
        assertEquals("@同名", draft.wire())
    }
}
