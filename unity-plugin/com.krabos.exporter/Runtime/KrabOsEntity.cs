using UnityEngine;

namespace KrabOS.Exporter
{
    public enum KrabEntityKind : byte
    {
        Solid = 0,
        Player = 1,
        Coin = 2,
        Hazard = 3,
        Goal = 4,
        Decor = 5,
    }

    /// <summary>
    /// Optional component to tag any Unity GameObject for export into a KrabOS .KBG game bundle.
    /// Objects without this component can also be matched automatically by Unity Tag
    /// ("Player", "Coin", "Hazard", "Goal", "Solid").
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class KrabOsEntity : MonoBehaviour
    {
        public KrabEntityKind kind = KrabEntityKind.Solid;
        public Color tint = new Color(0.22f, 0.74f, 0.97f, 1f);
        public bool overrideSize;
        public Vector2 pixelSize = new Vector2(32, 16);
    }
}
