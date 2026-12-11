const SRT:&str="1\n00:00:00,500 --> 00:00:02,000\nHello <i>world</i> & friends\n\n2\n00:00:02,500 --> 00:00:04,000\nSecond cue\n";
const ASS: &str = r"[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}\Nnext line
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,{\an8}Top
";
const VTT:&str="WEBVTT\n\n00:00:00.600 --> 00:00:02.100\nWebVTT cue one\n\n00:00:02.600 --> 00:00:04.000\nWebVTT cue two\n";
