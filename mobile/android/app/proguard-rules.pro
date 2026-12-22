# kotlinx.serialization keeps generated serializers through its own rules;
# keep the protocol models' companions so reflection-free lookup works.
-keepclassmembers @kotlinx.serialization.Serializable class dev.loom.remote.** {
    *** Companion;
    kotlinx.serialization.KSerializer serializer(...);
}

# firebase-components:16.1.0 (pulled in by ML Kit barcode-scanning) only keeps
# ComponentRegistrar classes without their no-arg constructors; R8 full mode
# strips <init>() so ML Kit fails to instantiate BarcodeRegistrar at runtime.
-keep class * implements com.google.firebase.components.ComponentRegistrar {
    public <init>();
}

-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
