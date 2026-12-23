//! [INPUT]: depends on std only
//! [OUTPUT]: provides Lut, the in-memory 3D table, and Lut::parse for .cube text
//! [POS]: the only reader of .cube files; grade.rs uploads the table and applies the domain
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

/// Grid used for 1D files, the usual size of a 3D LUT.
const EXPANDED_SIZE: usize = 33;

/// A 3D LUT; red varies fastest. 1D .cube files are expanded to 3D on load.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    pub size: u32,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    /// size^3 entries.
    pub data: Vec<[f32; 3]>,
}

impl Lut {
    /// Parses .cube text. The error message is shown to the user as is.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut size_1d, mut size_3d) = (None, None);
        let (mut domain_min, mut domain_max) = ([0.0; 3], [1.0; 3]);
        let mut data: Vec<[f32; 3]> = Vec::new();

        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let at_line = |e: &str| format!("Line {} of this LUT {e}.", index + 1);
            let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            match key {
                "LUT_1D_SIZE" => size_1d = Some(size(rest, 65536)?),
                "LUT_3D_SIZE" => size_3d = Some(size(rest, 65)?),
                "DOMAIN_MIN" => domain_min = numbers(rest).map_err(at_line)?,
                "DOMAIN_MAX" => domain_max = numbers(rest).map_err(at_line)?,
                // Resolve writes one range for all three channels instead of DOMAIN_*.
                "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                    let [min, max] = numbers::<2>(rest).map_err(at_line)?;
                    (domain_min, domain_max) = ([min; 3], [max; 3]);
                }
                // TITLE and vendor extras carry no colour. "nan" is a number, not a keyword.
                _ if key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.parse::<f32>().is_err() => {}
                _ => data.push(numbers(line).map_err(at_line)?),
            }
        }

        let (size, expected) = match (size_1d, size_3d) {
            (None, None) => return Err("This is not a .cube LUT: it has no LUT_3D_SIZE line.".into()),
            (Some(_), Some(_)) => {
                return Err("This LUT combines a 1D and a 3D table. Export it again as a plain 3D LUT.".into())
            }
            (Some(n), None) => (EXPANDED_SIZE, n),
            (None, Some(n)) => (n, n * n * n),
        };
        if data.len() != expected {
            return Err(format!("This LUT is damaged: it should have {expected} colours but has {}.", data.len()));
        }
        if (0..3).any(|c| domain_min[c] >= domain_max[c]) {
            return Err("This LUT is damaged: its lowest input is not below its highest input.".into());
        }
        if size_1d.is_some() {
            data = expand(&data);
        }
        Ok(Self { size: size as u32, domain_min, domain_max, data })
    }
}

fn size(text: &str, max: usize) -> Result<usize, String> {
    text.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| (2..=max).contains(n))
        .ok_or_else(|| format!("This LUT has a size RustCam cannot use. It must be from 2 to {max}."))
}

fn numbers<const N: usize>(text: &str) -> Result<[f32; N], &'static str> {
    const WRONG: &str = "does not hold the numbers it should";
    let mut out = [0.0f32; N];
    let mut words = text.split_whitespace();
    for value in &mut out {
        *value = words.next().and_then(|w| w.parse().ok()).ok_or(WRONG)?;
    }
    if words.next().is_some() {
        return Err(WRONG);
    }
    if out.iter().any(|v| !v.is_finite()) {
        return Err("holds a number that is infinite or not a number");
    }
    Ok(out)
}

/// Three 1D curves as a 3D grid, so the shader has a single code path.
fn expand(table: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let curve: Vec<[f32; 3]> = (0..EXPANDED_SIZE)
        .map(|i| {
            let at = i as f32 / (EXPANDED_SIZE - 1) as f32 * (table.len() - 1) as f32;
            let low = (at as usize).min(table.len() - 2);
            let t = at - low as f32;
            std::array::from_fn(|c| table[low][c] * (1.0 - t) + table[low + 1][c] * t)
        })
        .collect();
    let mut data = Vec::with_capacity(EXPANDED_SIZE.pow(3));
    for blue in &curve {
        for green in &curve {
            for red in &curve {
                data.push([red[0], green[1], blue[2]]);
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORNERS: &str = "0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    fn cube(header: &str) -> Result<Lut, String> {
        Lut::parse(&format!("{header}\n{CORNERS}"))
    }

    #[test]
    fn reads_a_messy_but_valid_file() {
        let text = format!(
            "\u{feff}# made by hand\nTITLE \"0.5 #1 look\"\n\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 -0.5\n\
             DOMAIN_MAX 1.0 2 1e0\nVENDOR_KEY x\n  0 0\t0  # black\n{}",
            &CORNERS[6..]
        );
        for text in [text.clone(), text.replace('\n', "\r\n")] {
            let lut = Lut::parse(&text).unwrap();
            assert_eq!((lut.size, lut.data.len()), (2, 8));
            assert_eq!((lut.domain_min, lut.domain_max), ([0.0, 0.0, -0.5], [1.0, 2.0, 1.0]));
            assert_eq!(lut.data[1], [1.0, 0.0, 0.0], "red varies fastest");
        }
    }

    #[test]
    fn reads_the_resolve_input_range() {
        let lut = cube("LUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE -0.25 1.5").unwrap();
        assert_eq!((lut.domain_min, lut.domain_max), ([-0.25; 3], [1.5; 3]));
    }

    #[test]
    fn expands_1d_curves_per_channel() {
        let lut = Lut::parse("LUT_1D_SIZE 3\nLUT_1D_INPUT_RANGE 0 1\n0 1 0\n0.25 0.5 0\n1 0 0.5\n").unwrap();
        assert_eq!((lut.size, lut.data.len()), (33, 33 * 33 * 33));
        assert_eq!(lut.data[0], [0.0, 1.0, 0.0]);
        assert_eq!(lut.data[8], [0.125, 1.0, 0.0], "red moves alone, halfway to the second point");
        assert_eq!(lut.data[33 * 33 * 33 - 1], [1.0, 0.0, 0.5]);
    }

    #[test]
    fn reads_the_largest_grid() {
        let mut text = String::from("LUT_3D_SIZE 65\n");
        for i in 0..65 * 65 * 65 {
            text.push_str(&format!("{:.6} 0.500000 0.250000\n", i as f32 / 274_625.0));
        }
        assert_eq!(Lut::parse(&text).unwrap().data.len(), 274_625);
    }

    #[test]
    fn rejects_bad_files() {
        for (header, reason) in [
            ("", "no LUT_3D_SIZE"),
            ("LUT_3D_SIZE 1", "size"),
            ("LUT_3D_SIZE 66", "size"),
            ("LUT_3D_SIZE two", "size"),
            ("LUT_1D_SIZE 65537", "size"),
            ("LUT_1D_SIZE 2\nLUT_3D_SIZE 2", "combines"),
            ("LUT_3D_SIZE 3", "27 colours but has 8"),
            ("LUT_3D_SIZE 2\n0 0 0", "8 colours but has 9"),
            ("LUT_3D_SIZE 2\nDOMAIN_MIN 1 0 0", "lowest input"),
            ("LUT_3D_SIZE 2\nDOMAIN_MAX 1 1", "Line 2"),
            ("LUT_3D_SIZE 2\n0 0", "Line 2"),
            ("LUT_3D_SIZE 2\n0 0 0 0", "Line 2"),
            ("LUT_3D_SIZE 2\n0 0,5 0", "Line 2"),
            ("LUT_3D_SIZE 2\nnan 0 0", "not a number"),
            ("LUT_3D_SIZE 2\n0 inf 0", "infinite"),
            ("LUT_3D_SIZE 2\n0 0 1e99", "infinite"),
        ] {
            let error = cube(header).unwrap_err();
            assert!(error.contains(reason), "{header:?} gave {error:?}");
        }
    }
}
