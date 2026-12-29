# JNA and UniFFI bindings
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure {
    public <fields>;
    public <init>(...);
}
-keep class io.github.fariszr.selo.engine.** { *; }
-keep class io.github.fariszr.selo.Native {
    public static native <methods>;
    native <methods>;
}
-dontwarn com.sun.jna.**
-dontwarn java.awt.**

# Keep Selo frames readable without uploading source files or mapping files.
-keep,allowshrinking,allowoptimization class io.github.fariszr.selo.** { <methods>; }
-keepattributes SourceFile,LineNumberTable
