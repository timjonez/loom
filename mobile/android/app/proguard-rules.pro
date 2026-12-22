# kotlinx.serialization keeps generated serializers through its own rules;
# keep the protocol models' companions so reflection-free lookup works.
-keepclassmembers @kotlinx.serialization.Serializable class dev.loom.remote.** {
    *** Companion;
    kotlinx.serialization.KSerializer serializer(...);
}
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
