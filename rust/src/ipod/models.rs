use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    Unknown,
    First,
    Second,
    Third,
    Fourth,
    Photo,
    Mini1,
    Mini2,
    Shuffle1,
    Shuffle2,
    Shuffle3,
    Shuffle4,
    Nano1,
    Nano2,
    Nano3,
    Nano4,
    Nano5,
    Nano6,
    Video1,
    Video2,
    Classic1,
    Classic2,
    Classic3,
}

impl Generation {
    pub fn from_name(name: &str) -> Self {
        match name {
            "FIRST" => Self::First,
            "SECOND" => Self::Second,
            "THIRD" => Self::Third,
            "FOURTH" => Self::Fourth,
            "PHOTO" => Self::Photo,
            "MINI_1" => Self::Mini1,
            "MINI_2" => Self::Mini2,
            "SHUFFLE_1" => Self::Shuffle1,
            "SHUFFLE_2" => Self::Shuffle2,
            "SHUFFLE_3" => Self::Shuffle3,
            "SHUFFLE_4" => Self::Shuffle4,
            "NANO_1" => Self::Nano1,
            "NANO_2" => Self::Nano2,
            "NANO_3" => Self::Nano3,
            "NANO_4" => Self::Nano4,
            "NANO_5" => Self::Nano5,
            "NANO_6" => Self::Nano6,
            "VIDEO_1" => Self::Video1,
            "VIDEO_2" => Self::Video2,
            "CLASSIC_1" => Self::Classic1,
            "CLASSIC_2" => Self::Classic2,
            "CLASSIC_3" => Self::Classic3,
            _ => Self::Unknown,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown iPod",
            Self::First => "iPod 1st Gen",
            Self::Second => "iPod 2nd Gen",
            Self::Third => "iPod 3rd Gen",
            Self::Fourth => "iPod 4th Gen",
            Self::Photo => "iPod Photo",
            Self::Mini1 => "iPod Mini 1st Gen",
            Self::Mini2 => "iPod Mini 2nd Gen",
            Self::Shuffle1 => "iPod Shuffle 1st Gen",
            Self::Shuffle2 => "iPod Shuffle 2nd Gen",
            Self::Shuffle3 => "iPod Shuffle 3rd Gen",
            Self::Shuffle4 => "iPod Shuffle 4th Gen",
            Self::Nano1 => "iPod Nano 1st Gen",
            Self::Nano2 => "iPod Nano 2nd Gen",
            Self::Nano3 => "iPod Nano 3rd Gen",
            Self::Nano4 => "iPod Nano 4th Gen",
            Self::Nano5 => "iPod Nano 5th Gen",
            Self::Nano6 => "iPod Nano 6th Gen",
            Self::Video1 => "iPod Video (5th Gen)",
            Self::Video2 => "iPod Video (5.5G)",
            Self::Classic1 => "iPod Classic 1st Gen (6G)",
            Self::Classic2 => "iPod Classic 2nd Gen",
            Self::Classic3 => "iPod Classic 3rd Gen",
        }
    }

    /// Имя файла картинки устройства в `assets` (без встроенного nano 2G).
    pub fn image_name(self) -> &'static str {
        match self {
            Self::Mini1 | Self::Mini2 => "ipod_mini.png",
            Self::Nano1 => "ipod_nano1.png",
            Self::Nano2 => "ipod_nano2g.png",
            Self::Nano3 => "ipod_nano3.png",
            Self::Nano4 => "ipod_nano4.png",
            Self::Nano5 => "ipod_nano5.png",
            Self::Nano6 => "ipod_nano6.png",
            Self::Shuffle1 | Self::Shuffle2 | Self::Shuffle3 | Self::Shuffle4 => "ipod_shuffle.png",
            Self::Unknown => "ipod_unknown.png",
            _ => "ipod_classic.png",
        }
    }

    pub fn is_shuffle(self) -> bool {
        matches!(
            self,
            Self::Shuffle1 | Self::Shuffle2 | Self::Shuffle3 | Self::Shuffle4
        )
    }

    pub fn requires_hash(self) -> bool {
        matches!(
            self,
            Self::Nano3
                | Self::Nano4
                | Self::Nano5
                | Self::Nano6
                | Self::Classic1
                | Self::Classic2
                | Self::Classic3
        )
    }

    pub fn supports_artwork(self) -> bool {
        matches!(
            self,
            Self::Photo
                | Self::Video1
                | Self::Video2
                | Self::Nano1
                | Self::Nano2
                | Self::Nano3
                | Self::Nano4
                | Self::Nano5
                | Self::Nano6
                | Self::Classic1
                | Self::Classic2
                | Self::Classic3
        )
    }
}

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub number: String,
    pub capacity_gb: f64,
    pub generation: Generation,
    pub musicdirs: u8,
}

impl ModelInfo {
    pub fn display_name(&self) -> String {
        if self.capacity_gb <= 0.0 {
            return self.generation.display_name().to_string();
        }
        let capacity = if self.capacity_gb.fract() == 0.0 {
            format!("{}", self.capacity_gb as u32)
        } else {
            self.capacity_gb.to_string()
        };
        format!("{} ({capacity}GB)", self.generation.display_name())
    }
}

static MODELS: OnceLock<Vec<ModelInfo>> = OnceLock::new();
static SERIALS: OnceLock<HashMap<String, String>> = OnceLock::new();

const MODEL_DATA: &str = r#"8513|5|FIRST|20
8541|5|FIRST|20
8697|5|FIRST|20
8709|10|FIRST|20
8737|10|SECOND|20
8740|10|SECOND|20
8738|20|SECOND|50
8741|20|SECOND|50
8976|10|THIRD|20
8946|15|THIRD|50
9460|15|THIRD|50
9244|20|THIRD|50
8948|30|THIRD|50
9245|40|THIRD|50
9282|20|FOURTH|50
9787|25|FOURTH|50
9268|40|FOURTH|50
9160|4|MINI_1|6
9436|4|MINI_1|6
9435|4|MINI_1|6
9434|4|MINI_1|6
9437|4|MINI_1|6
9800|4|MINI_2|6
9802|4|MINI_2|6
9804|4|MINI_2|6
9806|4|MINI_2|6
9801|6|MINI_2|20
9803|6|MINI_2|20
9805|6|MINI_2|20
9807|6|MINI_2|20
A079|20|PHOTO|50
A127|20|PHOTO|50
9829|30|PHOTO|50
9585|40|PHOTO|50
9830|60|PHOTO|50
9586|60|PHOTO|50
9724|0.5|SHUFFLE_1|3
9725|1|SHUFFLE_1|3
A546|1|SHUFFLE_2|3
A947|1|SHUFFLE_2|3
A949|1|SHUFFLE_2|3
A951|1|SHUFFLE_2|3
A953|1|SHUFFLE_2|3
C167|1|SHUFFLE_2|3
B225|1|SHUFFLE_2|3
B233|1|SHUFFLE_2|3
B231|1|SHUFFLE_2|3
B227|1|SHUFFLE_2|3
B228|1|SHUFFLE_2|3
B229|1|SHUFFLE_2|3
B518|2|SHUFFLE_2|3
B520|2|SHUFFLE_2|3
B522|2|SHUFFLE_2|3
B524|2|SHUFFLE_2|3
B526|2|SHUFFLE_2|3
C306|2|SHUFFLE_3|3
C323|2|SHUFFLE_3|3
C381|2|SHUFFLE_3|3
C384|2|SHUFFLE_3|3
C387|2|SHUFFLE_3|3
B867|4|SHUFFLE_3|3
C164|4|SHUFFLE_3|3
C303|4|SHUFFLE_3|3
C307|4|SHUFFLE_3|3
C328|4|SHUFFLE_3|3
C331|4|SHUFFLE_3|3
C584|2|SHUFFLE_4|3
C585|2|SHUFFLE_4|3
C749|2|SHUFFLE_4|3
C750|2|SHUFFLE_4|3
C751|2|SHUFFLE_4|3
A350|1|NANO_1|3
A352|1|NANO_1|3
A004|2|NANO_1|3
A099|2|NANO_1|3
A005|4|NANO_1|6
A107|4|NANO_1|6
A002|30|VIDEO_1|50
A146|30|VIDEO_1|50
A003|60|VIDEO_1|50
A147|60|VIDEO_1|50
A452|30|VIDEO_1|50
A444|30|VIDEO_2|50
A446|30|VIDEO_2|50
A664|30|VIDEO_2|50
A448|80|VIDEO_2|50
A450|80|VIDEO_2|50
A477|2|NANO_2|3
A426|4|NANO_2|6
A428|4|NANO_2|6
A487|4|NANO_2|6
A489|4|NANO_2|6
A725|4|NANO_2|6
A726|8|NANO_2|6
A497|8|NANO_2|14
E436|40|FOURTH|50
S492|30|PHOTO|50
B029|80|CLASSIC_1|50
B147|80|CLASSIC_1|50
B145|160|CLASSIC_1|50
B150|160|CLASSIC_1|50
B562|120|CLASSIC_2|50
B565|120|CLASSIC_2|50
C293|160|CLASSIC_3|50
C297|160|CLASSIC_3|50
A978|4|NANO_3|6
A980|8|NANO_3|14
B261|8|NANO_3|14
B249|8|NANO_3|14
B253|8|NANO_3|14
B257|8|NANO_3|14
B480|4|NANO_4|14
B651|4|NANO_4|14
B654|4|NANO_4|14
B657|4|NANO_4|14
B660|4|NANO_4|14
B663|4|NANO_4|14
B666|4|NANO_4|14
B598|8|NANO_4|14
B732|8|NANO_4|14
B735|8|NANO_4|14
B739|8|NANO_4|14
B742|8|NANO_4|14
B745|8|NANO_4|14
B748|8|NANO_4|14
B751|8|NANO_4|14
B754|8|NANO_4|14
B903|16|NANO_4|14
B905|16|NANO_4|14
B907|16|NANO_4|14
B909|16|NANO_4|14
B911|16|NANO_4|14
B913|16|NANO_4|14
B915|16|NANO_4|14
B917|16|NANO_4|14
B918|16|NANO_4|14
C027|8|NANO_5|14
C031|8|NANO_5|14
C034|8|NANO_5|14
C037|8|NANO_5|14
C040|8|NANO_5|14
C043|8|NANO_5|14
C046|8|NANO_5|14
C049|8|NANO_5|14
C050|8|NANO_5|14
C060|16|NANO_5|14
C062|16|NANO_5|14
C064|16|NANO_5|14
C066|16|NANO_5|14
C068|16|NANO_5|14
C070|16|NANO_5|14
C072|16|NANO_5|14
C074|16|NANO_5|14
C075|16|NANO_5|14
C525|8|NANO_6|14
C688|8|NANO_6|14
C689|8|NANO_6|14
C690|8|NANO_6|14
C691|8|NANO_6|14
C692|8|NANO_6|14
C693|8|NANO_6|14
C526|16|NANO_6|14
C694|16|NANO_6|14
C695|16|NANO_6|14
C696|16|NANO_6|14
C697|16|NANO_6|14
C698|16|NANO_6|14
C699|16|NANO_6|14"#;

const SERIAL_DATA: &str = r#"0K5=C031
0K7=C034
0K9=C037
0KG=C040
0KJ=C043
0KL=C046
0KN=C049
0KQ=C050
0KS=C060
0KU=C062
0KW=C064
0KY=C066
0L0=C068
0L2=C070
0L4=C072
0L6=C074
0L8=C075
1GK=A546
1GL=A947
1GM=A949
1GN=A951
1GP=A953
1P1=B480
1P7=A980
1ZF=B562
1ZH=B518
2C5=B562
2C7=B565
2ME=B598
2MG=B867
37H=B654
37K=B657
37L=B660
37P=B663
37Q=B666
3NZ=B565
3QS=B732
3QT=B735
3QU=B739
3QW=B742
3QX=B745
3QY=B748
3QZ=B751
3R0=B754
3R2=B480
4NJ=C164
4NZ=B867
5B7=B903
5B8=B905
5B9=B907
5BA=B909
5BB=B911
5BC=B913
5BD=B915
5BE=B917
5BF=B918
5C1=B907
5C3=B909
5C5=B911
5C7=B913
5C9=B915
5D1=B917
5D3=B918
6V2=B261
6V4=B249
6V6=B253
6V9=B257
71M=B598
71P=B732
71R=B735
71V=C027
71Y=C031
721=C034
726=C037
728=B745
72A=C040
72C=B748
72E=B751
72F=C046
72G=B754
72K=C049
72L=C050
72Q=C060
72R=C062
72S=C064
72X=C066
734=C068
738=C070
739=C072
73A=C074
73B=C075
7U4=C306
7U6=C323
7U8=C381
7UA=C384
7UC=C387
891=C164
8CQ=C167
9ZS=C293
9ZU=C297
A1L=C303
A1S=C306
A1U=C307
A78=C323
A7B=C328
A7D=C331
ALB=C381
ALD=C384
ALG=C387
C60=9725
CMJ=C584
CMK=C585
CMN=C525
CMP=C526
DT6=C584
DT8=C585
DTA=C749
DTC=C750
DTE=C751
DVX=C688
DVY=C689
DW0=C690
DW1=C691
DW2=C692
DW3=C693
DW4=C694
DW5=C695
DW6=C696
DW7=C697
DW8=C698
DW9=C699
FDM=C749
FDN=C750
FDP=C751
LG6=8541
MJ2=8541
ML1=8709
MMB=8737
MMC=8738
MME=8709
MMF=8741
NAM=8541
NGE=8740
NGH=8740
NLW=8946
NLY=8948
NM7=8948
NRH=8976
PFV=9724
PFW=9160
PNT=9244
PNU=9245
PQ5=9244
PQ7=9268
PRC=9160
PS9=9282
Q8U=9282
QGV=9724
QKJ=9434
QKK=9435
QKL=9436
QKM=9437
QKN=9434
QKP=9435
QKQ=9436
QKR=9437
QQF=9460
R5Q=9585
R5R=9586
R5T=9586
R80=9724
RS9=9724
RSA=9725
S2X=9787
S41=9800
S42=9801
S43=9802
S44=9803
S45=9804
S47=9806
S48=9807
S4C=9800
S4J=9806
SAY=9829
SAZ=9830
SB1=9830
SZ9=A002
SZA=A003
SZB=A004
SZC=A005
SZT=A005
SZU=A003
SZV=A004
SZW=A004
TDS=A079
TDU=A079
TJT=A099
TJU=A099
TK2=A107
TK3=A107
TM2=A127
TSX=9724
TSY=9725
TXK=A146
TXL=A147
TXM=A146
TXN=A147
UNA=A350
UNB=A350
UPR=A352
UPS=A352
V8T=A426
V8U=A426
V8W=A428
V8X=A428
V95=A450
V96=A450
V9K=A444
V9L=A444
V9M=A446
V9N=A446
V9P=A448
V9Q=A448
V9R=A450
V9S=A450
V9V=9787
VKL=A489
VQ5=A477
VQ6=A477
VQH=A487
VQJ=A487
VQK=A489
VQM=A446
VQT=A497
VQU=A497
VTE=A546
VTF=A546
W9G=A664
WEC=A002
WED=A002
WEE=A146
WEF=A146
WEG=A002
WEH=A002
WEJ=A146
WEK=A146
WEL=A002
WL2=A725
WL3=A725
WU9=A444
WUC=A450
X9A=A726
X9B=A726
XQ5=A947
XQS=A947
XQV=A949
XQX=A949
XQY=A951
XR1=A953
Y0P=A978
Y0R=A980
Y5N=B029
YMU=B145
YMV=B147
YMX=B150
YQ7=B147
YX6=B225
YX7=B228
YX8=A951
YX9=B225
YXA=B233
YXH=B145
YXK=B150
YXR=B249
YXT=B253
YXV=B257
YXX=B261"#;

fn models() -> &'static Vec<ModelInfo> {
    MODELS.get_or_init(|| {
        MODEL_DATA
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('|');
                Some(ModelInfo {
                    number: parts.next()?.to_string(),
                    capacity_gb: parts.next()?.parse().ok()?,
                    generation: Generation::from_name(parts.next()?),
                    musicdirs: parts.next()?.parse().ok()?,
                })
            })
            .collect()
    })
}

fn serials() -> &'static HashMap<String, String> {
    SERIALS.get_or_init(|| {
        SERIAL_DATA
            .lines()
            .filter_map(|line| {
                let (suffix, number) = line.split_once('=')?;
                Some((suffix.to_string(), number.to_string()))
            })
            .collect()
    })
}

pub fn lookup_model(number: &str) -> Option<&'static ModelInfo> {
    let trimmed = number.trim();
    let key = trimmed
        .trim_start_matches(['x', 'X'])
        .trim_start_matches(['m', 'M'])
        .trim()
        .to_ascii_uppercase();
    models()
        .iter()
        .find(|model| model.number.eq_ignore_ascii_case(&key))
}

pub fn lookup_serial(serial: &str) -> Option<&'static ModelInfo> {
    let start = serial.len().checked_sub(3)?;
    let suffix = serial.get(start..)?.to_ascii_uppercase();
    let number = serials().get(&suffix)?;
    models().iter().find(|model| model.number == *number)
}

pub fn lookup_usb_product(product_id: u16, capacity_gb: Option<f64>) -> Option<&'static ModelInfo> {
    let generations: &[Generation] = match product_id {
        0x1201 => &[Generation::Third],
        0x1203 => &[Generation::Fourth],
        0x1204 => &[Generation::Photo],
        0x1205 => &[Generation::Mini1, Generation::Mini2],
        0x1209 => &[Generation::Video1, Generation::Video2],
        0x120a => &[Generation::Nano1],
        0x1260 => &[Generation::Nano2],
        0x1261 => &[
            Generation::Classic1,
            Generation::Classic2,
            Generation::Classic3,
        ],
        0x1262 => &[Generation::Nano3],
        0x1263 => &[Generation::Nano4],
        0x1265 => &[Generation::Nano5],
        0x1266 => &[Generation::Nano6],
        0x1300 => &[Generation::Shuffle1],
        0x1301 => &[Generation::Shuffle2],
        0x1302 => &[Generation::Shuffle3],
        0x1303 => &[Generation::Shuffle4],
        _ => return None,
    };
    if generations.len() == 1 {
        return models()
            .iter()
            .find(|model| model.generation == generations[0]);
    }
    let capacity = capacity_gb?;
    let mut first_match = None;
    for model in models()
        .iter()
        .filter(|model| generations.contains(&model.generation) && model.capacity_gb > 0.0)
    {
        let ratio = capacity / model.capacity_gb;
        if (0.85..=1.15).contains(&ratio) {
            if first_match
                .as_ref()
                .is_some_and(|(generation, _)| *generation != model.generation)
            {
                return None;
            }
            first_match.get_or_insert((model.generation, model));
        }
    }
    first_match.map(|(_, model)| model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_table_matches_pygpod_coverage() {
        assert_eq!(models().len(), 168);
        let nano2 = lookup_model("xA726").unwrap();
        assert_eq!(nano2.generation, Generation::Nano2);
        assert_eq!(nano2.capacity_gb, 8.0);
        assert_eq!(nano2.display_name(), "iPod Nano 2nd Gen (8GB)");
        assert!(lookup_model("M B029").is_some());
        assert!(lookup_model("not-a-model").is_none());
    }

    #[test]
    fn usb_product_fallback_matches_pygpod_rules() {
        assert_eq!(
            lookup_usb_product(0x1260, None).unwrap().generation,
            Generation::Nano2
        );
        assert!(lookup_usb_product(0x1261, None).is_none());
        assert_eq!(
            lookup_usb_product(0x1261, Some(80.0)).unwrap().generation,
            Generation::Classic1
        );
        assert!(lookup_usb_product(0xffff, Some(8.0)).is_none());
    }

    #[test]
    fn serial_fallback_and_capabilities_match_pygpod() {
        let classic = lookup_serial("1ABCY5N").unwrap();
        assert_eq!(classic.number, "B029");
        assert_eq!(classic.generation, Generation::Classic1);
        assert!(classic.generation.supports_artwork());
        assert!(lookup_serial("x").is_none());
        assert!(lookup_serial("ABCUNKNOWN").is_none());
        assert!(Generation::Shuffle3.is_shuffle());
        assert!(!Generation::Mini1.supports_artwork());
    }
}

#[cfg(test)]
mod image_tests {
    use super::Generation;

    #[test]
    fn images_follow_generations() {
        assert_eq!(Generation::Nano2.image_name(), "ipod_nano2g.png");
        assert_eq!(Generation::Nano1.image_name(), "ipod_nano1.png");
        assert_eq!(Generation::Nano4.image_name(), "ipod_nano4.png");
        assert_eq!(Generation::Classic3.image_name(), "ipod_classic.png");
        assert_eq!(Generation::Video2.image_name(), "ipod_classic.png");
        assert_eq!(Generation::Mini2.image_name(), "ipod_mini.png");
        assert_eq!(Generation::Shuffle2.image_name(), "ipod_shuffle.png");
        assert_eq!(Generation::Unknown.image_name(), "ipod_unknown.png");
    }
}
