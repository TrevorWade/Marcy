# Add project specific ProGuard rules here.
# Included automatically by `build.gradle.kts` (`release.proguardFiles` matches `**/*.pro`).
#
# Preserve runtime annotations, generic signatures, and inner/enclosing class metadata
# required by Tauri's reflective Android plugin dispatcher and `@InvokeArg` deserialization.
# Preserve Tauri plugin classes, bridge annotations, and @InvokeArg DTOs
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod
-keep class app.tauri.** { *; }
# Keep all plugin classes (`MarcyAudioPlugin`, `MarcyAudioBridge`, `MarcyMediaSessionService`,
# `MarcyEqAudioProcessor`, and `@InvokeArg` DTOs) so JNI/reflection lookup never breaks under R8.
-keep class com.marcy.audio.** { *; }
# Keep host `MainActivity` referenced from AndroidManifest.xml and Tauri launcher code.
-keep class com.marcy.player.** { *; }
# Ensure annotated bridge entry points keep their exact names and signatures across plugins.
-keepclassmembers class * {
    @app.tauri.annotation.Command <methods>;
    @app.tauri.annotation.PermissionCallback <methods>;
    @app.tauri.annotation.ActivityCallback <methods>;
}

# Preserve Media3 components referenced via manifest/reflection
-keep class androidx.media3.session.MediaButtonReceiver { *; }