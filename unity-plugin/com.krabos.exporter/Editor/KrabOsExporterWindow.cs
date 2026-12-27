using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace KrabOS.Exporter.Editor
{
    /// <summary>
    /// Unity Editor window: Window -> KrabOS -> Export Game (.KBG).
    /// Serializes the active scene into the exact KRABGAM1 v1 format parsed by crates/common/src/kbg.rs.
    /// </summary>
    public sealed class KrabOsExporterWindow : EditorWindow
    {
        private const int ArenaW = 384;
        private const int ArenaH = 240;
        private const int MaxEntities = 48;

        private string gameTitle = "My Unity KrabGame";
        private int modeIndex = 1; // 0 = Top-Down, 1 = Platformer
        private Color background = new Color32(0x0B, 0x15, 0x30, 0xFF);
        private Rect worldBounds = new Rect(-12f, -7.5f, 24f, 15f);
        private string outputPath = "GAME.KBG";
        private string statusMessage = "";

        [MenuItem("Window/KrabOS/Export Game (.KBG)")]
        public static void OpenWindow()
        {
            var win = GetWindow<KrabOsExporterWindow>("KrabOS Exporter");
            win.minSize = new Vector2(360, 280);
        }

        private void OnGUI()
        {
            GUILayout.Label("KrabOS 0.4 Game Bundle Exporter (.KBG)", EditorStyles.boldLabel);
            EditorGUILayout.Space(4);

            gameTitle = EditorGUILayout.TextField("Game Title (<=32B)", gameTitle);
            modeIndex = EditorGUILayout.Popup("Mode", modeIndex, new[] { "Top-Down (WASD)", "Platformer (Gravity + Jump)" });
            background = EditorGUILayout.ColorField("Background", background);
            worldBounds = EditorGUILayout.RectField("World Bounds", worldBounds);

            EditorGUILayout.BeginHorizontal();
            outputPath = EditorGUILayout.TextField("Output .KBG", outputPath);
            if (GUILayout.Button("...", GUILayout.Width(32)))
            {
                string chosen = EditorUtility.SaveFilePanel("Export KrabOS Game", "", "GAME.KBG", "kbg");
                if (!string.IsNullOrEmpty(chosen))
                    outputPath = chosen;
            }
            EditorGUILayout.EndHorizontal();

            EditorGUILayout.Space(8);
            if (GUILayout.Button("Export Active Scene -> .KBG", GUILayout.Height(34)))
            {
                ExportScene();
            }

            if (!string.IsNullOrEmpty(statusMessage))
            {
                EditorGUILayout.HelpBox(statusMessage, MessageType.Info);
            }
        }

        private struct ExportItem
        {
            public KrabEntityKind kind;
            public short x, y;
            public ushort w, h;
            public uint rgb;
        }

        private void ExportScene()
        {
            var items = new List<ExportItem>();
            var scene = SceneManager.GetActiveScene();
            foreach (var root in scene.GetRootGameObjects())
            {
                CollectRecursive(root.transform, items);
                if (items.Count >= MaxEntities) break;
            }

            if (items.Count == 0)
            {
                statusMessage = "No tagged objects or KrabOsEntity components found in scene.";
                return;
            }

            try
            {
                using (var fs = File.Open(outputPath, FileMode.Create, FileAccess.Write))
                using (var bw = new BinaryWriter(fs))
                {
                    // Header (48 bytes, matches KRABGAM1 v1 spec in crates/common/src/kbg.rs)
                    bw.Write(Encoding.ASCII.GetBytes("KRABGAM1")); // 0..8
                    bw.Write((ushort)1);                           // 8..10 version
                    bw.Write((byte)modeIndex);                     // 10 mode
                    bw.Write((byte)Math.Min(items.Count, MaxEntities)); // 11 count
                    bw.Write(ToRgb(background));                   // 12..16 bg_rgb

                    var titleBytes = new byte[32];
                    var rawTitle = Encoding.UTF8.GetBytes(gameTitle ?? "Game");
                    Array.Copy(rawTitle, titleBytes, Math.Min(rawTitle.Length, 32));
                    bw.Write(titleBytes);                          // 16..48 title

                    // Entities (16 bytes each)
                    foreach (var it in items)
                    {
                        bw.Write((byte)it.kind);   // 0
                        bw.Write((byte)0);         // 1 pad
                        bw.Write(it.x);            // 2..4
                        bw.Write(it.y);            // 4..6
                        bw.Write(it.w);            // 6..8
                        bw.Write(it.h);            // 8..10
                        bw.Write((ushort)0);       // 10..12 pad
                        bw.Write(it.rgb);          // 12..16
                    }
                }
                statusMessage = $"Exported {items.Count} entities to {outputPath} ({48 + items.Count * 16} bytes). Copy into \\OS\\ or KRAB_DATA and click it in KrabOS Files!";
            }
            catch (Exception ex)
            {
                statusMessage = "Export failed: " + ex.Message;
            }
        }

        private void CollectRecursive(Transform tr, List<ExportItem> items)
        {
            if (items.Count >= MaxEntities) return;

            var comp = tr.GetComponent<KrabOsEntity>();
            KrabEntityKind? kind = null;
            Color col = Color.white;

            if (comp != null)
            {
                kind = comp.kind;
                col = comp.tint;
            }
            else if (TryInferKindFromTag(tr.gameObject.tag, out var inferred))
            {
                kind = inferred;
                var sr = tr.GetComponent<SpriteRenderer>();
                var mr = tr.GetComponent<Renderer>();
                if (sr != null) col = sr.color;
                else if (mr != null && mr.sharedMaterial != null) col = mr.sharedMaterial.color;
            }

            if (kind.HasValue)
            {
                Vector3 pos = tr.position;
                Vector3 scl = tr.lossyScale;
                float pw = comp != null && comp.overrideSize ? comp.pixelSize.x : Mathf.Abs(scl.x) * (ArenaW / Mathf.Max(worldBounds.width, 0.01f));
                float ph = comp != null && comp.overrideSize ? comp.pixelSize.y : Mathf.Abs(scl.y) * (ArenaH / Mathf.Max(worldBounds.height, 0.01f));
                float normX = (pos.x - worldBounds.xMin) / Mathf.Max(worldBounds.width, 0.01f);
                float normY = 1f - ((pos.y - worldBounds.yMin) / Mathf.Max(worldBounds.height, 0.01f));

                int w = Mathf.Clamp(Mathf.RoundToInt(pw), 4, ArenaW);
                int h = Mathf.Clamp(Mathf.RoundToInt(ph), 4, ArenaH);
                int x = Mathf.Clamp(Mathf.RoundToInt(normX * ArenaW - w * 0.5f), 0, ArenaW - w);
                int y = Mathf.Clamp(Mathf.RoundToInt(normY * ArenaH - h * 0.5f), 0, ArenaH - h);

                items.Add(new ExportItem
                {
                    kind = kind.Value,
                    x = (short)x,
                    y = (short)y,
                    w = (ushort)w,
                    h = (ushort)h,
                    rgb = ToRgb(col),
                });
            }

            for (int i = 0; i < tr.childCount; i++)
                CollectRecursive(tr.GetChild(i), items);
        }

        private static bool TryInferKindFromTag(string tag, out KrabEntityKind kind)
        {
            switch (tag)
            {
                case "Player": kind = KrabEntityKind.Player; return true;
                case "Coin": kind = KrabEntityKind.Coin; return true;
                case "Hazard": kind = KrabEntityKind.Hazard; return true;
                case "Goal":
                case "Finish": kind = KrabEntityKind.Goal; return true;
                case "Solid": kind = KrabEntityKind.Solid; return true;
                default: kind = KrabEntityKind.Decor; return false;
            }
        }

        private static uint ToRgb(Color c)
        {
            Color32 b = c;
            return ((uint)b.r << 16) | ((uint)b.g << 8) | b.b;
        }
    }
}
