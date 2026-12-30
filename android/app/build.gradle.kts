import com.android.build.api.artifact.SingleArtifact
import com.android.tools.build.bundletool.commands.DumpCommand
import java.io.ByteArrayOutputStream
import java.io.PrintStream
import java.util.Properties
import javax.inject.Inject
import org.gradle.api.DefaultTask
import org.gradle.api.file.ConfigurableFileCollection
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.FileSystemOperations
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.provider.ListProperty
import org.gradle.api.provider.Property
import org.gradle.api.tasks.Input
import org.gradle.api.tasks.InputFile
import org.gradle.api.tasks.InputFiles
import org.gradle.api.tasks.OutputDirectory
import org.gradle.api.tasks.PathSensitive
import org.gradle.api.tasks.PathSensitivity
import org.gradle.api.tasks.TaskAction
import org.gradle.process.ExecOperations

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

abstract class BuildNativeTask : DefaultTask() {
    @get:Input
    abstract val profile: Property<String>

    @get:Input
    abstract val abis: ListProperty<String>

    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val scriptFile: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val cargoLock: RegularFileProperty

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val crateSources: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val jniLibsDir: DirectoryProperty

    @get:OutputDirectory
    abstract val kotlinDir: DirectoryProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @get:Inject
    abstract val fs: FileSystemOperations

    @TaskAction
    fun buildNative() {
        val jniOut = jniLibsDir.get().asFile
        val kotlinOut = kotlinDir.get().asFile
        fs.delete {
            delete(jniOut, kotlinOut)
        }
        jniOut.mkdirs()
        kotlinOut.mkdirs()
        execOperations.exec {
            commandLine(
                listOf(
                    scriptFile.get().asFile.absolutePath,
                    profile.get(),
                    jniOut.absolutePath,
                    kotlinOut.absolutePath,
                ) + abis.get()
            )
        }
    }
}

val requestedAbis = providers.gradleProperty("selo.abis")
    .orElse("arm64-v8a,armeabi-v7a,x86_64")
    .map { raw -> raw.split(",").map(String::trim).filter(String::isNotEmpty) }

val keystorePropsFile = rootProject.file("keystore.properties")
val keystoreProps = Properties().apply {
    if (keystorePropsFile.isFile) {
        keystorePropsFile.inputStream().use(::load)
    }
}

fun signingProp(envName: String, propName: String): String? =
    System.getenv(envName)?.takeIf { it.isNotBlank() }
        ?: keystoreProps.getProperty(propName)?.takeIf { it.isNotBlank() }

val releaseStoreFile = signingProp("SELO_KEYSTORE_FILE", "storeFile")
val releaseStorePassword = signingProp("SELO_KEYSTORE_PASSWORD", "storePassword")
val releaseKeyAlias = signingProp("SELO_KEY_ALIAS", "keyAlias")
val releaseKeyPassword = signingProp("SELO_KEY_PASSWORD", "keyPassword")
val hasReleaseSigning = !releaseStoreFile.isNullOrBlank() &&
    !releaseStorePassword.isNullOrBlank() &&
    !releaseKeyAlias.isNullOrBlank() &&
    !releaseKeyPassword.isNullOrBlank()

val releaseVersionName = System.getenv("SELO_VERSION_NAME")?.takeIf { it.isNotBlank() } ?: "0.1.0"
val releaseVersionCode = System.getenv("SELO_VERSION_CODE")?.toIntOrNull() ?: 100

// Keep sync, lint and ordinary APK builds usable without the Play upload key.
val checkPlayRelease = tasks.register("checkPlayRelease") {
    val signed = hasReleaseSigning
    val version = releaseVersionName
    val code = releaseVersionCode
    doLast {
        check(signed) { "Configure all four release signing credentials for Play." }
        val stable = Regex("""(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]?)\.(0|[1-9][0-9]?)""")
        val (major, minor, patch) = checkNotNull(stable.matchEntire(version)) {
            "Set SELO_VERSION_NAME to X.Y.Z with minor and patch in 0..99."
        }.destructured
        val expected = major.toLong() * 10000 + minor.toInt() * 100 + patch.toInt()
        check(code in 901..2_100_000_000 && code.toLong() == expected) {
            "Set SELO_VERSION_CODE to major * 10000 + minor * 100 + patch in 901..2100000000."
        }
    }
}
tasks.matching { it.name == "packagePlay" || it.name == "packagePlayBundle" }.configureEach {
    dependsOn(checkPlayRelease)
}

abstract class GenerateTranslations : DefaultTask() {
    @get:OutputDirectory
    abstract val resources: DirectoryProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @get:Inject
    abstract val fs: FileSystemOperations

    @TaskAction
    fun generate() {
        fs.delete { delete(resources) }
        execOperations.exec {
            commandLine("python3", "../../locales/build.py", "android", resources.get().asFile)
        }
    }
}

android {
    namespace = "io.github.fariszr.selo"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    defaultConfig {
        applicationId = "io.github.fariszr.selo"
        minSdk = 30
        targetSdk = 36
        versionCode = releaseVersionCode
        versionName = releaseVersionName
        buildConfigField("boolean", "IS_PLAY", "false")
        buildConfigField("String", "SENTRY_DSN", "\"\"")

        ndk {
            abiFilters.addAll(requestedAbis.get())
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = rootProject.file(releaseStoreFile!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            if (hasReleaseSigning && System.getenv("SELO_PRODUCTION") == "true") {
                buildConfigField("String", "SENTRY_DSN", "\"https://08daaa367533b758f178cee63bc5a44c@o4511192693014528.ingest.de.sentry.io/4512687544139856\"")
            }
            signingConfig = if (hasReleaseSigning) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
        create("play") {
            initWith(getByName("release"))
            matchingFallbacks += "release"
            signingConfig = signingConfigs.findByName("release")
            buildConfigField("boolean", "IS_PLAY", "true")
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    sourceSets {
        for (variant in listOf("debug", "release")) {
            getByName(variant) {
                manifest.srcFile("src/direct/AndroidManifest.xml")
                java.directories.add("src/direct/java")
                res.directories.add("src/direct/res")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
        resources {
            excludes += setOf(
                "/META-INF/{AL2.0,LGPL2.1}",
                "/META-INF/versions/**",
            )
        }
    }
}

// The two optimized variants use the same Rust libraries and bindings.
val nativeTasks = listOf("debug", "release").associateWith { profileName ->
    val cap = profileName.replaceFirstChar { it.uppercase() }
    tasks.register<BuildNativeTask>("buildNative$cap") {
        profile.set(profileName)
        abis.set(requestedAbis)
        scriptFile.set(rootProject.file("native.sh"))
        cargoLock.set(rootProject.file("../Cargo.lock"))
        crateSources.from(
            rootProject.fileTree("../crates") {
                exclude("**/target/**")
            }
        )
        jniLibsDir.set(layout.buildDirectory.dir("generated/native/$profileName/jniLibs"))
        kotlinDir.set(layout.buildDirectory.dir("generated/native/$profileName/kotlin"))
    }
}

androidComponents {
    onVariants(selector().withBuildType("play")) { variant ->
        val bundle = variant.artifacts.get(SingleArtifact.BUNDLE)
        tasks.register("verifyPlayBundle") {
            inputs.file(bundle)
            doLast {
                // Inspect what ships, including contributions from library manifests.
                val output = ByteArrayOutputStream()
                DumpCommand.builder()
                    .setBundlePath(bundle.get().asFile.toPath())
                    .setDumpTarget(DumpCommand.DumpTarget.MANIFEST)
                    .setOutputStream(PrintStream(output))
                    .build().execute()
                val manifest = output.toString()
                for (blocked in listOf(
                    "REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", "USE_FULL_SCREEN_INTENT",
                    "BIND_ACCESSIBILITY_SERVICE", "android.accessibilityservice", ".ClipboardAccess",
                )) {
                    check(blocked !in manifest) { "Unexpected Play manifest entry: $blocked" }
                }
                for (required in listOf(
                    "FOREGROUND_SERVICE", "FOREGROUND_SERVICE_CONNECTED_DEVICE",
                    "FOREGROUND_SERVICE_DATA_SYNC", "FOREGROUND_SERVICE_MEDIA_PLAYBACK",
                )) {
                    check("\"android.permission.$required\"" in manifest) { "Missing Play permission: $required" }
                }
            }
        }
    }

    onVariants { variant ->
        val cap = variant.name.replaceFirstChar { it.uppercase() }
        val translations = tasks.register<GenerateTranslations>("generate${cap}Translations") {
            inputs.dir("../../locales")
            inputs.file("src/main/res/values/strings.xml")
        }
        variant.sources.res?.addGeneratedSourceDirectory(translations, GenerateTranslations::resources)
        val task = nativeTasks.getValue(if (variant.buildType == "debug") "debug" else "release")
        variant.sources.jniLibs?.addGeneratedSourceDirectory(task, BuildNativeTask::jniLibsDir)
        variant.sources.kotlin?.addGeneratedSourceDirectory(task, BuildNativeTask::kotlinDir)
        tasks.matching { it.name == "pre${cap}Build" }.configureEach {
            dependsOn(task)
        }
    }
}

dependencies {
    testImplementation(libs.junit)

    implementation(platform(libs.compose.bom))
    implementation(libs.compose.material3)
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.graphics)
    implementation(libs.compose.foundation)

    implementation(libs.activity.compose)
    implementation(libs.core.ktx)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.work.runtime.ktx)

    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.compose)

    implementation(libs.zxing.core)
    implementation("${libs.jna.get()}@aar")

    implementation(libs.unifiedpush.connector)
    implementation(libs.unifiedpush.fcm)

    implementation(libs.coroutines.android)
    // The core SDK has no Android startup provider or installation identifier.
    implementation(libs.sentry)
}
