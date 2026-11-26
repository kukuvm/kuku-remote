#!/usr/bin/env python3
"""Wire Tauri generated Android project with one productFlavor (`controller`, `agent`, or `full`)."""

import os
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent
ANDROID_GEN = ROOT / "src-tauri" / "gen" / "android"
SETTINGS_GRADLE = ANDROID_GEN / "settings.gradle"
APP_BUILD_GRADLE = ANDROID_GEN / "app" / "build.gradle.kts"
PLUGIN_GRADLE = ROOT / "plugins" / "tauri-plugin-kuku-android" / "build.gradle.kts"

FLAVOR_META = {
    "controller": ("com.kukuvm.remote", "KuKu Remote"),
    "agent": ("com.kukuvm.remote.agent", "KuKu Agent"),
    "full": ("com.kukuvm.remote.full", "KuKu Remote Pro"),
}


def patch_settings():
    text = SETTINGS_GRADLE.read_text(encoding="utf-8")
    # Ensure tauri.settings.gradle exists before apply from
    tauri_settings = ANDROID_GEN / "tauri.settings.gradle"
    if not tauri_settings.exists():
        tauri_settings.write_text("// Tauri plugin projects placeholder\n", encoding="utf-8")
    snippet = (
        "\ninclude ':tauri-plugin-kuku-android'\n"
        "project(':tauri-plugin-kuku-android').projectDir = file('../../../plugins/tauri-plugin-kuku-android')\n"
    )
    if ":tauri-plugin-kuku-android" not in text:
        SETTINGS_GRADLE.write_text(text + snippet, encoding="utf-8")


def patch_app_gradle(flavor: str):
    app_id, app_label = FLAVOR_META[flavor]
    tauri_build = ANDROID_GEN / "app" / "tauri.build.gradle.kts"
    if not tauri_build.exists():
        tauri_build.write_text("// Tauri build hook placeholder\n", encoding="utf-8")

    text = APP_BUILD_GRADLE.read_text(encoding="utf-8")
    text = re.sub(r"compileSdk\s*=\s*\d+", "compileSdk = 36", text)
    text = re.sub(r"targetSdk\s*=\s*\d+", "targetSdk = 35", text)
    text = re.sub(r"minSdk\s*=\s*\d+", "minSdk = 29", text)
    text = re.sub(r'applicationId\s*=\s*"[^"]+"', f'applicationId = "{app_id}"', text)

    if "missingDimensionStrategy" not in text:
        text = text.replace(
            'defaultConfig {',
            f'defaultConfig {{\n        missingDimensionStrategy("edition", "{flavor}")',
            1,
        )

    if ":tauri-plugin-kuku-android" not in text:
        text = text.replace(
            "dependencies {",
            'dependencies {\n    implementation(project(":tauri-plugin-kuku-android"))',
            1,
        )
    APP_BUILD_GRADLE.write_text(text, encoding="utf-8")

    strings_xml = ANDROID_GEN / "app" / "src" / "main" / "res" / "values" / "strings.xml"
    if strings_xml.exists():
        strings_xml.write_text(
            f'<resources>\n    <string name="app_name">"{app_label}"</string>\n'
            f'    <string name="main_activity_title">"{app_label}"</string>\n</resources>\n',
            encoding="utf-8",
        )


def patch_plugin_gradle():
    # Align plugin Gradle DSL with AGP 9.3.1 / Kotlin 2.2 (use appcompat/core or tauri-android if available)
    text = PLUGIN_GRADLE.read_text(encoding="utf-8")
    if "JvmTarget" not in text and "kotlinOptions" in text:
        text = text.replace(
            "    kotlinOptions {\n        jvmTarget = \"17\"\n    }",
            "",
        )
    PLUGIN_GRADLE.write_text(text, encoding="utf-8")


def patch_build_task():
    for bt in (ANDROID_GEN / "buildSrc").rglob("BuildTask.kt"):
        text = bt.read_text(encoding="utf-8")
        if 'val executable = """node"""' in text:
            bt.write_text(
                text.replace('val executable = """node"""', 'val executable = """pnpm"""'),
                encoding="utf-8",
            )


def patch_cargo_feature(flavor: str):
    cargo_toml = ROOT / "src-tauri" / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    updated = re.sub(
        r'default\s*=\s*\["flavor-[a-z]+"\]',
        f'default = ["flavor-{flavor}"]',
        text,
    )
    cargo_toml.write_text(updated, encoding="utf-8")


def main():
    flavor = os.environ.get("KUKU_ANDROID_FLAVOR", "controller").strip()
    if flavor not in FLAVOR_META:
        raise SystemExit(f"Unsupported flavor: {flavor}")
    if not ANDROID_GEN.exists():
        raise SystemExit(f"Generated Android project missing at {ANDROID_GEN}")
    patch_settings()
    patch_app_gradle(flavor)
    patch_build_task()
    patch_cargo_feature(flavor)
    print(f"Configured Android edition={flavor} ({FLAVOR_META[flavor][0]}) cleanly!")


if __name__ == "__main__":
    main()
