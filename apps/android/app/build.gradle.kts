import com.android.build.api.artifact.SingleArtifact
import java.util.zip.ZipFile
import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    alias(libs.plugins.android)
    alias(libs.plugins.compose)
    alias(libs.plugins.serialization)
}

/** Builds the core for this computer and generates the Kotlin bindings from it. */
@CacheableTask
abstract class GenerateBindings @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val rustSources: ConfigurableFileCollection
    @get:Internal abstract val rustRoot: DirectoryProperty
    @get:Internal abstract val targetDir: DirectoryProperty
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val target = targetDir.get().asFile
        fun cargo(vararg arguments: String) = exec.exec {
            workingDir = rustRoot.get().asFile
            environment("CARGO_TARGET_DIR", target.path)
            environment("CARGO_BUILD_JOBS", maxOf(2, Runtime.getRuntime().availableProcessors() / 2).toString())
            environment("CARGO_INCREMENTAL", "0")
            commandLine("cargo", "gc", *arguments)
        }
        cargo("build", "-p", "hl-mobile")
        val library = System.mapLibraryName("hl_mobile")
        cargo(
            "run", "-p", "hl-mobile", "--features", "bindgen", "--bin", "uniffi-bindgen", "--",
            "generate", "--library", target.resolve("debug/$library").path, "--language", "kotlin", "--no-format",
            "--out-dir", outputDir.get().asFile.path,
        )
    }
}

/** Cross-compiles the core for phones (arm64) and emulators (x86_64). */
@CacheableTask
abstract class BuildRustLibraries @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val rustSources: ConfigurableFileCollection
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val minSdk: Property<Int>
    @get:Internal abstract val ndk: DirectoryProperty
    @get:Internal abstract val rustRoot: DirectoryProperty
    @get:Internal abstract val targetDir: DirectoryProperty
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun build() {
        exec.exec {
            workingDir = rustRoot.get().asFile
            environment("CARGO_TARGET_DIR", targetDir.get().asFile.path)
            environment("CARGO_BUILD_JOBS", maxOf(2, Runtime.getRuntime().availableProcessors() / 2).toString())
            environment("CARGO_INCREMENTAL", "0")
            environment("ANDROID_NDK_HOME", ndk.get().asFile.path)
            commandLine(
                listOf("cargo", "gc", "ndk") + abis.get().flatMap { listOf("-t", it) } +
                    listOf("-P", minSdk.get().toString(), "-o", outputDir.get().asFile.path) +
                    listOf("build", "--release", "-p", "hl-mobile"),
            )
        }
    }
}

/** Proves that the software passkey for tests is in the debug app, and in no release app. */
abstract class CheckSoftwarePasskey : DefaultTask() {
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val apps: ConfigurableFileCollection
    @get:Input abstract val expected: Property<Boolean>
    @get:Input abstract val marker: Property<String>

    @TaskAction
    fun check() {
        val found = apps.asFileTree.files.filter { it.extension == "apk" || it.extension == "aab" }
        if (found.isEmpty()) throw GradleException("There is no app to check")
        val wanted = marker.get()
        for (app in found) {
            val has = ZipFile(app).use { zip ->
                val code = zip.entries().asSequence().filter { it.name.endsWith(".dex") }.toList()
                if (code.isEmpty()) throw GradleException("${app.name} has no code to check")
                code.any { entry -> String(zip.getInputStream(entry).use { it.readBytes() }, Charsets.ISO_8859_1).contains(wanted) }
            }
            if (has != expected.get()) throw GradleException("${app.name}: the software passkey is ${if (has) "in this app. It must not be released." else "missing, so the check itself is broken."}")
        }
    }
}

val oldestAndroid = 29
/** Set `-Panamnesis.abis=arm64-v8a` to save time and disk while developing. */
val rustAbis = providers.gradleProperty("anamnesis.abis").map { it.split(",") }.getOrElse(listOf("arm64-v8a", "x86_64"))
val rust: File = providers.gradleProperty("anamnesis.rustRoot").orNull?.let(::file) ?: rootDir.resolve("../..").canonicalFile
val cargoTarget: File = providers.gradleProperty("anamnesis.cargoTargetDir").orNull?.let(::file) ?: rootDir.resolve("../../target-android").canonicalFile
/** Where the bindings are made on this computer. It may be shared with other Rust work. */
val hostTarget: File = providers.gradleProperty("anamnesis.hostTargetDir").orNull?.let(::file) ?: cargoTarget
val rustInputs = fileTree(rust) { include("Cargo.toml", "Cargo.lock", "crates/**/*.rs", "crates/**/*.toml", "crates/**/*.json", "crates/**/*.md") }

val generateBindings = tasks.register<GenerateBindings>("generateBindings") {
    rustSources.from(rustInputs)
    rustRoot = rust
    targetDir = hostTarget
}

android {
    namespace = "app.anamnesis"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    buildToolsVersion = "37.0.0"
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "app.anamnesis"
        minSdk = oldestAndroid
        targetSdk = 37
        // A release sets both from its tag (.github/RELEASING.md).
        versionCode = providers.gradleProperty("anamnesis.versionCode").map(String::toInt).getOrElse(100099)
        versionName = providers.gradleProperty("anamnesis.versionName").getOrElse("0.1.0")
        ndk { abiFilters += rustAbis }
        buildConfigField(
            "String", "DEFAULT_SERVER",
            "\"${providers.gradleProperty("anamnesis.serverUrl").getOrElse("https://anamnesis.powehi.dev")}\"",
        )
    }
    flavorDimensions += "data"
    productFlavors {
        create("real") { dimension = "data" }
        create("demo") {
            dimension = "data"
            applicationIdSuffix = ".demo"
            versionNameSuffix = "-demo"
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    // Invented people are compiled into the demo app and the tests, never into the real app.
    sourceSets {
        getByName("demo").kotlin.directories.add("src/sample/kotlin")
        getByName("testReal").kotlin.directories.add("src/sample/kotlin")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
    testOptions.unitTests {
        isIncludeAndroidResources = true
        all {
            it.maxHeapSize = "1536m"
            it.systemProperty("robolectric.graphicsMode", "NATIVE")
            // The tests use the real core, built for this computer.
            it.systemProperty("jna.library.path", hostTarget.resolve("debug").path)
            it.dependsOn(generateBindings)
            providers.gradleProperty("screenshots").orNull?.let { dir ->
                it.systemProperty("roborazzi.test.record", "true")
                it.systemProperty("anamnesis.screenshots", dir)
            }
        }
    }
    lint {
        warningsAsErrors = false
        abortOnError = true
        disable += listOf("GradleDependency", "NewerVersionAvailable", "AndroidGradlePluginVersion")
    }
    packaging.resources.excludes += listOf("/META-INF/{AL2.0,LGPL2.1}")
}

val buildRustLibraries = tasks.register<BuildRustLibraries>("buildRustLibraries") {
    rustSources.from(rustInputs)
    abis = rustAbis
    minSdk = oldestAndroid
    ndk = androidComponents.sdkComponents.ndkDirectory
    rustRoot = rust
    targetDir = cargoTarget
    mustRunAfter(generateBindings)
}
val softwarePasskeyChecks = mutableListOf<TaskProvider<CheckSoftwarePasskey>>()
androidComponents.onVariants { variant ->
    variant.sources.kotlin?.addGeneratedSourceDirectory(generateBindings, GenerateBindings::outputDir)
    variant.sources.jniLibs?.addGeneratedSourceDirectory(buildRustLibraries, BuildRustLibraries::outputDir)
    if (variant.flavorName == "real") {
        val release = variant.buildType == "release"
        fun checks(what: String, app: Provider<out FileSystemLocation>) = tasks.register<CheckSoftwarePasskey>("checkSoftwarePasskeyIn${what}Real${if (release) "Release" else "Debug"}") {
            apps.from(app)
            expected = !release
            marker = "anamnesis-software-passkey-for-debug-builds-only"
        }.also { softwarePasskeyChecks.add(it) }
        val apk = checks("Apk", variant.artifacts.get(SingleArtifact.APK))
        // Building an app to give away always runs the check on it.
        if (release) {
            val bundle = checks("Bundle", variant.artifacts.get(SingleArtifact.BUNDLE))
            tasks.configureEach {
                if (name == "assembleRealRelease") dependsOn(apk)
                if (name == "bundleRealRelease") dependsOn(bundle)
            }
        }
    }
}
tasks.register("checkSoftwarePasskey") {
    description = "Looks into the finished real apps: the software passkey may only be in the debug one."
    dependsOn(provider { softwarePasskeyChecks.filter { "Apk" in it.name } })
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.navsuite)
    implementation(libs.compose.icons)
    implementation(libs.compose.preview)
    implementation(libs.activity.compose)
    implementation(libs.navigation.compose)
    implementation(libs.lifecycle.compose)
    implementation(libs.lifecycle.viewmodel)
    implementation(libs.core.ktx)
    implementation(libs.biometric)
    implementation(libs.glance.appwidget)
    implementation(libs.work)
    implementation(libs.glance.material3)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.exif)
    implementation(libs.zxing)
    // Reads text on the phone. The model is part of the app.
    implementation(libs.mlkit.text)
    implementation(libs.coroutines.android)
    implementation(variantOf(libs.jna) { artifactType("aar") })
    implementation(libs.serialization.json)
    implementation(libs.credentials)
    implementation(libs.credentials.play)
    debugImplementation(libs.compose.tooling)
    debugImplementation(libs.compose.test.manifest)

    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.test)
    testImplementation(libs.junit.ext)
    testImplementation(libs.jna) // The native part for this computer.
    testImplementation(libs.work.testing)
    testImplementation(libs.robolectric)
    testImplementation(libs.roborazzi)
    testImplementation(libs.roborazzi.compose)
    testImplementation(libs.coroutines.test)
}
