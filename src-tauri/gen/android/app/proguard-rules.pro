# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile

# What the page calls on the shell is found by name and by its annotation.
-keepattributes RuntimeVisibleAnnotations
-keepclassmembers class app.soffy.MainActivity$Shell {
  @android.webkit.JavascriptInterface public <methods>;
}

# Rust names these classes (src-tauri/src/keystore.rs, installer.rs), and
# Tauri finds their commands by their annotation and calls them by name.
-keep class app.soffy.KeystorePlugin {
  public <init>(android.app.Activity);
  @app.tauri.annotation.Command public <methods>;
}
-keep class app.soffy.InstallerPlugin {
  public <init>(android.app.Activity);
  @app.tauri.annotation.Command public <methods>;
}
