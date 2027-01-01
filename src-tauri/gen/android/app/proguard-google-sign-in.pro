# Rust names this class (src-tauri/src/google.rs) and Tauri finds its commands
# by their annotations and calls them by name: none of it may be renamed,
# dropped or stripped of its annotations in a release build.
-keepattributes RuntimeVisibleAnnotations
-keep class app.soffy.GoogleSignInPlugin {
  public <init>(android.app.Activity);
  @app.tauri.annotation.Command public <methods>;
  @app.tauri.annotation.ActivityCallback <methods>;
}
