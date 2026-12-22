# «Backend en un proceso aparte»: Rust calls these through JNI by name.
-keep class com.gabriel.notia.NotiaBackendBridge { *; }
-keep class com.gabriel.notia.NotiaBackendService { *; }
-keepclasseswithmembernames class com.gabriel.notia.** {
    native <methods>;
}
