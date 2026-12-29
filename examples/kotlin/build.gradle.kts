plugins {
    application
    id("org.jetbrains.kotlin.jvm") version libs.versions.kotlin
}
dependencies {
    // On Android, take `@aar` of the same version.
    implementation(libs.jna)
    implementation(libs.serialization.json)
}
kotlin { jvmToolchain(21) }
// `run.sh` puts the bindings there, and the library next to them.
val generated = layout.buildDirectory.dir("sdk")
sourceSets.main { kotlin.srcDir(generated) }
application {
    mainClass = "MainKt"
    applicationDefaultJvmArgs = listOf("-Djna.library.path=${generated.get()}", "--enable-native-access=ALL-UNNAMED")
}
