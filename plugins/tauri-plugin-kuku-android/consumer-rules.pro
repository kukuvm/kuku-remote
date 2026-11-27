-keep class com.kukuvm.remote.** { *; }
-keepclasseswithmembers class * {
    @app.tauri.annotation.Command <methods>;
}
-keepattributes *Annotation*
