pluginManagement { repositories { mavenCentral(); gradlePluginPortal() } }
dependencyResolutionManagement {
    repositories { mavenCentral() }
    versionCatalogs { create("libs") { from(files("../../apps/android/gradle/libs.versions.toml")) } }
}
rootProject.name = "first-entry"
