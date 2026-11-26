#!/usr/bin/env python3
"""Configure generated Tauri Android Gradle project with KuKu Remote's 3 productFlavors."""

import os
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ANDROID_GEN = ROOT / "apps" / "kuku-remote" / "src-tauri" / "gen" / "android"
SETTINGS_GRADLE = ANDROID_GEN / "settings.gradle.kts"
APP_BUILD_GRADLE = ANDROID_GEN / "app" / "build.gradle.kts"


def patch_settings():
    text = SETTINGS_GRADLE.read_text(encoding="utf-8")
    snippet = (
        '\ninclude(":tauri-plugin-kuku-android")\n'
        'project(":tauri-plugin-kuku-android").projectDir = file("../../plugins/tauri-plugin-kuku-android")\n'
    )
    if ":tauri-plugin-kuku-android" not in text:
        SETTINGS_GRADLE.write_text(text + snippet, encoding="utf-8")


def patch_app_gradle():
    text = APP_BUILD_GRADLE.read_text(encoding="utf-8")
    flavor_block = '''
    flavorDimensions += "edition"
    productFlavors {
        create("controller") {
            dimension = "edition"
            applicationId = "com.kukuvm.remote"
            resValue("string", "app_name", "KuKu Remote")
        }
        create("agent") {
            dimension = "edition"
            applicationId = "com.kukuvm.remote.agent"
            resValue("string", "app_name", "KuKu Agent")
        }
        create("full") {
            dimension = "edition"
            applicationId = "com.kukuvm.remote.full"
            resValue("string", "app_name", "KuKu Remote Pro")
        }
    }
'''
    if 'flavorDimensions += "edition"' not in text:
        # Insert inside android { ... } block
        m = re.search(r"android\s*\{", text)
        if not m:
            raise RuntimeError("Could not find android { block in app/build.gradle.kts")
        idx = m.end()
        text = text[:idx] + "\n" + flavor_block + text[idx:]

    if ':tauri-plugin-kuku-android' not in text:
        if "dependencies {" in text:
            text = text.replace(
                "dependencies {",
                'dependencies {\n    implementation(project(":tauri-plugin-kuku-android"))',
                1,
            )
        else:
            text += '\ndependencies {\n    implementation(project(":tauri-plugin-kuku-android"))\n}\n'

    APP_BUILD_GRADLE.write_text(text, encoding="utf-8")


def patch_cargo_feature(flavor: str):
    cargo_toml = ROOT / "apps" / "kuku-remote" / "src-tauri" / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    updated = re.sub(
        r'default\s*=\s*\["flavor-[a-z]+"\]',
        f'default = ["flavor-{flavor}"]',
        text,
    )
    cargo_toml.write_text(updated, encoding="utf-8")


def main():
    flavor = os.environ.get("KUKU_ANDROID_FLAVOR", "full").strip()
    if flavor not in ("controller", "agent", "full"):
        raise SystemExit(f"Unsupported flavor: {flavor}")
    if not ANDROID_GEN.exists():
        raise SystemExit(f"Generated Android project missing at {ANDROID_GEN}")
    patch_settings()
    patch_app_gradle()
    patch_cargo_feature(flavor)
    print(f"Configured Android 3-flavor Gradle + Rust feature flavor-{flavor}")


if __name__ == "__main__":
    main()
