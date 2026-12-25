# Add project specific ProGuard rules here.
# Preserve Tauri plugin classes, bridge annotations, and @InvokeArg DTOs
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod
-keep class app.tauri.** { *; }
-keep class com.marcy.audio.** { *; }
-keep class com.marcy.player.** { *; }
-keepclassmembers class * {
    @app.tauri.annotation.Command <methods>;
    @app.tauri.annotation.PermissionCallback <methods>;
    @app.tauri.annotation.ActivityCallback <methods>;
}

# Preserve Media3 components referenced via manifest/reflection
-keep class androidx.media3.session.MediaButtonReceiver { *; }