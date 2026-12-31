# 保留 flutter_rust_bridge JNI / FFI 原生桥接符号，防止 R8 裁剪
-keep class com.pandesk.** { *; }
-keep class net.java.dev.jna.** { *; }
-dontwarn net.java.dev.jna.**

# 保留 media_kit / libmpv Android JNI 与反射桥接类
-keep class com.alexmercerind.** { *; }
-keepclassmembers class io.flutter.embedding.engine.FlutterEngine {
  private io.flutter.embedding.engine.FlutterJNI flutterJNI;
}
