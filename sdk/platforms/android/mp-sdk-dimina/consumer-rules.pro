# MpPlatform reads the selected runtime AAR version instead of a compile-time constant.
-keep class com.didi.dimina.BuildConfig {
    public static final java.lang.String SDK_VERSION;
}
