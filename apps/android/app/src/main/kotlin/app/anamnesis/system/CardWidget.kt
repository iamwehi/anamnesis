package app.anamnesis.system

import android.content.Context
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.GlanceTheme
import androidx.glance.LocalSize
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.cornerRadius
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.updateAll
import androidx.glance.background
import androidx.glance.layout.Column
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.padding
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import app.anamnesis.AnamnesisApp

/** The lines that the user picked for everyone to see. It never opens the record. */
class CardWidget : GlanceAppWidget() {
    override val sizeMode = SizeMode.Exact

    suspend fun refresh(context: Context) = updateAll(context)

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val cards = (context.applicationContext as AnamnesisApp).outside.cards
        provideContent {
            val card by cards.now.collectAsState()
            GlanceTheme {
                Column(GlanceModifier.fillMaxSize().background(GlanceTheme.colors.widgetBackground).cornerRadius(16.dp).padding(12.dp)) {
                    val plain = TextStyle(GlanceTheme.colors.onSurface, 13.sp)
                    val strong = TextStyle(GlanceTheme.colors.onSurface, 15.sp, FontWeight.Bold)
                    val card = card
                    if (card == null) Text("Emergency card: choose the lines in the app", style = plain)
                    else {
                        Text(card.name ?: "Emergency card", style = strong, maxLines = 1)
                        // The title and the last line take two of the places.
                        val most = ((LocalSize.current.height.value - 24) / 20).toInt().minus(2).coerceAtLeast(1)
                        card.lines.take(most).forEach { Text("${Outside.sectionName(it.section)}: ${it.text}", style = plain, maxLines = 1) }
                        // Never let a short list look complete.
                        if (card.lines.size > most) Text("${card.lines.size - most} more in the app", style = plain, maxLines = 1)
                    }
                }
            }
        }
    }
}
class CardWidgetReceiver : GlanceAppWidgetReceiver() { override val glanceAppWidget = CardWidget() }
