# 保留 flutter_rust_bridge JNI / FFI 原生桥接符号，防止 R8 裁剪
-keep class com.pandesk.** { *; }
-keep class net.java.dev.jna.** { *; }
-dontwarn net.java.dev.jna.**
