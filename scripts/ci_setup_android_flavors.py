#!/usr/bin/env python3
"""Wire generated Tauri Android project for a KuKu Remote edition (`controller`, `agent`, `full`)."""

import os
import pathlib
import re
import shutil
import sys

def resolve_remote_root() -> pathlib.Path:
    here = pathlib.Path(__file__).resolve().parent
    candidate = here.parent
    if (candidate / "src-tauri" / "Cargo.toml").exists():
        return candidate
    alt = candidate / "kuku-remote"
    if (alt / "src-tauri" / "Cargo.toml").exists():
        return alt
    raise SystemExit(f"Could not locate kuku-remote root from {__file__}")


REMOTE_ROOT = resolve_remote_root()
ANDROID_GEN = REMOTE_ROOT / "src-tauri" / "gen" / "android"
APP_BUILD_GRADLE = ANDROID_GEN / "app" / "build.gradle.kts"
PLUGIN_GRADLE = REMOTE_ROOT / "plugins" / "tauri-plugin-kuku-android" / "build.gradle.kts"

FLAVOR_META = {
    "controller": ("com.kukuvm.remote", "KuKu Remote"),
    "agent": ("com.kukuvm.remote.agent", "KuKu Agent"),
    "full": ("com.kukuvm.remote.full", "KuKu Remote Pro"),
}


def patch_settings():
    settings_kts = ANDROID_GEN / "settings.gradle.kts"
    settings_groovy = ANDROID_GEN / "settings.gradle"

    tauri_settings = ANDROID_GEN / "tauri.settings.gradle"
    if not tauri_settings.exists():
        tauri_settings.write_text("// Tauri plugin projects placeholder\n", encoding="utf-8")

    if settings_kts.exists():
        text = settings_kts.read_text(encoding="utf-8")
        if ":tauri-plugin-kuku-android" not in text:
            snippet = (
                '\ninclude(":tauri-plugin-kuku-android")\n'
                'project(":tauri-plugin-kuku-android").projectDir = file("../../../plugins/tauri-plugin-kuku-android")\n'
            )
            settings_kts.write_text(text + snippet, encoding="utf-8")
    elif settings_groovy.exists():
        text = settings_groovy.read_text(encoding="utf-8")
        if ":tauri-plugin-kuku-android" not in text:
            snippet = (
                "\ninclude ':tauri-plugin-kuku-android'\n"
                "project(':tauri-plugin-kuku-android').projectDir = file('../../../plugins/tauri-plugin-kuku-android')\n"
            )
            settings_groovy.write_text(text + snippet, encoding="utf-8")
    else:
        raise SystemExit(f"No settings.gradle(.kts) found under {ANDROID_GEN}")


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

    app_ver = "0.1.0.0000"
    for v_cand in (REMOTE_ROOT / "VERSION", REMOTE_ROOT.parent / "VERSION"):
        if v_cand.exists():
            app_ver = v_cand.read_text(encoding="utf-8").strip()
            break
    else:
        tauri_conf = REMOTE_ROOT / "src-tauri" / "tauri.conf.json"
        if tauri_conf.exists():
            import json
            raw_v = json.loads(tauri_conf.read_text(encoding="utf-8")).get("version", "0.1.0")
            parts = raw_v.split(".")
            app_ver = f"{raw_v}.{int(parts[2]):04d}" if len(parts) == 3 and parts[2].isdigit() else raw_v
    ver_parts = app_ver.split(".")
    build_seq = (1000 + int(ver_parts[3])) if len(ver_parts) == 4 and ver_parts[3].isdigit() else 1000
    text = re.sub(r'versionName\s*=\s*[^\n]+', f'versionName = "{app_ver}"', text)
    text = re.sub(r'versionCode\s*=\s*[^\n]+', f'versionCode = {build_seq}', text)

    if "abiFilters" not in text:
        text = text.replace(
            "defaultConfig {",
            'defaultConfig {\n        ndk {\n            abiFilters += "arm64-v8a"\n        }',
            1,
        )

    if "missingDimensionStrategy" in text:
        text = re.sub(
            r'missingDimensionStrategy\("edition",\s*"[^"]+"\)',
            f'missingDimensionStrategy("edition", "{flavor}")',
            text,
        )
    else:
        text = text.replace(
            "defaultConfig {",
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
            f'<resources>\n'
            f'    <string name="app_name">{app_label}</string>\n'
            f'    <string name="main_activity_title">{app_label}</string>\n'
            f'</resources>\n',
            encoding="utf-8",
        )


def patch_manifest_deeplink():
    xml_dir = ANDROID_GEN / "app" / "src" / "main" / "res" / "xml"
    xml_dir.mkdir(parents=True, exist_ok=True)
    net_cfg = xml_dir / "network_security_config.xml"
    net_cfg.write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<network-security-config>\n'
        '    <base-config cleartextTrafficPermitted="false" />\n'
        '    <domain-config cleartextTrafficPermitted="true">\n'
        '        <domain includeSubdomains="true">127.0.0.1</domain>\n'
        '        <domain includeSubdomains="true">localhost</domain>\n'
        '        <domain includeSubdomains="true">tauri.localhost</domain>\n'
        '        <domain includeSubdomains="true">ipc.localhost</domain>\n'
        '        <domain includeSubdomains="true">kukuota.localhost</domain>\n'
        '    </domain-config>\n'
        '</network-security-config>\n',
        encoding="utf-8",
    )

    file_paths_cfg = xml_dir / "file_paths.xml"
    file_paths_cfg.write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<paths xmlns:android="http://schemas.android.com/apk/res/android">\n'
        '    <files-path name="my_app_files" path="." />\n'
        '    <cache-path name="my_cache_images" path="." />\n'
        '    <external-files-path name="my_ext_files" path="." />\n'
        '    <external-path name="my_images" path="." />\n'
        '</paths>\n',
        encoding="utf-8",
    )

    manifest = ANDROID_GEN / "app" / "src" / "main" / "AndroidManifest.xml"
    if not manifest.exists():
        return
    text = manifest.read_text(encoding="utf-8")
    if "android:networkSecurityConfig" not in text:
        text = text.replace(
            "<application\n",
            '<application\n        android:networkSecurityConfig="@xml/network_security_config"\n',
            1,
        )
    if "android:supportsPictureInPicture" not in text:
        text = text.replace(
            'android:name=".MainActivity"',
            'android:supportsPictureInPicture="true"\n            android:name=".MainActivity"',
            1,
        )
    if 'android:scheme="kukuremote"' not in text:
        intent = (
            '\n            <intent-filter>\n'
            '                <action android:name="android.intent.action.VIEW" />\n'
            '                <category android:name="android.intent.category.DEFAULT" />\n'
            '                <category android:name="android.intent.category.BROWSABLE" />\n'
            '                <data android:scheme="kukuremote" />\n'
            '            </intent-filter>\n'
        )
        if "</activity>" in text:
            text = text.replace("</activity>", intent + "        </activity>", 1)
    manifest.write_text(text, encoding="utf-8")


def patch_plugin_gradle():
    if not PLUGIN_GRADLE.exists():
        return
    text = PLUGIN_GRADLE.read_text(encoding="utf-8")
    if "JvmTarget" not in text and "kotlinOptions" in text:
        text = text.replace(
            '    kotlinOptions {\n        jvmTarget = "17"\n    }',
            "",
        )
        PLUGIN_GRADLE.write_text(text, encoding="utf-8")


def patch_build_task():
    build_src = ANDROID_GEN / "buildSrc"
    if not build_src.exists():
        return
    for bt in build_src.rglob("BuildTask.kt"):
        text = bt.read_text(encoding="utf-8")
        if 'val executable = """node"""' in text:
            bt.write_text(
                text.replace('val executable = """node"""', 'val executable = """pnpm"""'),
                encoding="utf-8",
            )


def patch_cargo_feature(flavor: str):
    cargo_toml = REMOTE_ROOT / "src-tauri" / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    updated = re.sub(
        r'default\s*=\s*\["flavor-[a-z]+"\]',
        f'default = ["flavor-{flavor}"]',
        text,
    )
    if updated != text:
        cargo_toml.write_text(updated, encoding="utf-8")


def sync_brand_icons():
    src_android_icons = REMOTE_ROOT / "src-tauri" / "icons" / "android"
    dst_res = ANDROID_GEN / "app" / "src" / "main" / "res"
    if src_android_icons.exists() and dst_res.exists():
        for mipmap_dir in src_android_icons.glob("mipmap-*"):
            target_dir = dst_res / mipmap_dir.name
            target_dir.mkdir(parents=True, exist_ok=True)
            for png in mipmap_dir.glob("*.png"):
                shutil.copy2(png, target_dir / png.name)
    values_dir = dst_res / "values"
    if values_dir.exists():
        for xml_file in values_dir.glob("*.xml"):
            txt = xml_file.read_text(encoding="utf-8")
            if "ic_launcher_background" in txt:
                updated = re.sub(
                    r'(<color\s+name="ic_launcher_background">)\s*#[0-9A-Fa-f]+\s*(</color>)',
                    r"\1#18181B\2",
                    txt,
                )
                xml_file.write_text(updated, encoding="utf-8")


def patch_main_activity():
    main_kt = (
        ANDROID_GEN
        / "app"
        / "src"
        / "main"
        / "java"
        / "com"
        / "kukuvm"
        / "remote"
        / "MainActivity.kt"
    )
    if not main_kt.parent.exists():
        return
    main_kt.write_text(
        """package com.kukuvm.remote

import android.content.res.Configuration
import android.os.Bundle
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  private var appWebView: WebView? = null

  override val handleBackNavigation: Boolean = false

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    appWebView = webView
  }

  override fun onUserLeaveHint() {
    super.onUserLeaveHint()
    KukuPipBridge.maybeEnterOnUserLeave(this)
  }

  override fun onPause() {
    super.onPause()
    if (isInPictureInPictureMode) {
      runCatching {
        appWebView?.onResume()
        appWebView?.resumeTimers()
      }
    }
  }

  override fun onPictureInPictureModeChanged(
    isInPictureInPictureMode: Boolean,
    newConfig: Configuration,
  ) {
    super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
    KukuPipBridge.notifyWebViewPipChanged(appWebView, isInPictureInPictureMode)
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    onBackPressedDispatcher.addCallback(
      this,
      object : OnBackPressedCallback(true) {
        override fun handleOnBackPressed() {
          val wv = appWebView
          if (wv == null) {
            moveTaskToBack(true)
            return
          }
          wv.evaluateJavascript(
            "(typeof window.__kukuHandleAndroidBack === 'function' ? window.__kukuHandleAndroidBack() : 'minimize')"
          ) { rawResult ->
            val normalized = rawResult?.trim()?.trim('"') ?: "minimize"
            if (normalized != "handled") {
              moveTaskToBack(true)
            }
          }
        }
      },
    )
  }
}
""",
        encoding="utf-8",
    )


def main():
    flavor = (sys.argv[1] if len(sys.argv) > 1 else os.environ.get("KUKU_ANDROID_FLAVOR", "full")).strip()
    if flavor not in FLAVOR_META:
        raise SystemExit(f"Unsupported KUKU_ANDROID_FLAVOR: {flavor}")
    if not ANDROID_GEN.exists():
        raise SystemExit(f"Generated Android project missing at {ANDROID_GEN}")
    patch_settings()
    patch_app_gradle(flavor)
    patch_manifest_deeplink()
    patch_plugin_gradle()
    patch_build_task()
    patch_cargo_feature(flavor)
    sync_brand_icons()
    patch_main_activity()
    print(f"Configured Android flavor={flavor} ({FLAVOR_META[flavor][0]}) at {ANDROID_GEN}")


if __name__ == "__main__":
    main()
