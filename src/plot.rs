//! Data for a figure that a host draws itself, next to the picture that a program has made of the same numbers.
//!
//! Only a host that asks for `plots` ever hears of it. To everybody else such a file is a kept file like any other. Here it is
//! only looked at: nothing is drawn, and nothing in it is ever carried out. See `docs/protocol.md`.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use serde::Deserialize;

/// What the name of such a file ends with.
pub const ENDING: &str = ".figure.json";

/// No host has to read more than this.
pub const LARGEST: u64 = 4 << 20;
const SERIES: usize = 64;
const POINTS: usize = 20_000;
const NUMBERS: usize = 200_000;
const LINES: usize = 200;
const PARAMETERS: usize = 3;
const VALUES: usize = 200;
const SHOWN: usize = 600;
const COLUMNS: usize = 6;
const TEXT: usize = 400;

/// What a model has to know about showing something, once for as long as it can see it.
pub const NOTE: &str = "Lemma note: This application shows figures itself. Most answers need none. A number, a formula, a short table \
    or a proof is an answer by itself, so make no picture for these, and none that only decorates. Plot if the user asks for it or if \
    the point cannot be followed without it, and then one figure, not several. Never draw with characters. To show a file that one of \
    your programs has kept, name it once, where it belongs, on a line of its own: ![what it shows](artifact:ID) with the ID from \
    `kept`. Offer no download, give no other path or link to it, and do not speak of files that were not kept or that nobody has to \
    see. What you do not name stays in the list of files.\n\
    If the reader gains from looking at single points, changing a parameter or turning a surface, let the same program keep \
    NAME.figure.json as well, made from the same numbers as the picture, and name that one instead of the picture. The reader then \
    explores it without asking you again, so put every case into it that is worth a look, computed and never guessed. It is \
    {\"figure\":1,\"static\":\"NAME.png\",\"title\":\"...\",\"source\":\"computed\",\"about\":\"how the numbers were made and what was \
    assumed\",\"parameters\":[{\"name\":\"n\",\"label\":\"degree $n$\",\"unit\":\"\",\"values\":[1,3,5],\"start\":3}],\"plot\":{\"x\":{\"label\":\"$x$\",\
    \"unit\":\"\",\"scale\":\"linear\"},\"y\":{\"label\":\"$y$\",\"unit\":\"\",\"scale\":\"linear\"},\"series\":[{\"name\":\"$P_n(x)$\",\
    \"draw\":\"line\",\"x\":[0,1],\"y\":[0,1],\"when\":{\"n\":1},\"columns\":[{\"label\":\"absolute error\",\"unit\":\"\",\"values\":[0,0.16]}]}]},\
    \"shown\":[{\"label\":\"$P_n$\",\"tex\":\"x\",\"when\":{\"n\":1}},{\"label\":\"price\",\"value\":\"10.45\",\"unit\":\"USD\"}]}. \
    `source` is observed, estimated, computed or synthetic. `draw` is line, points or both: points are never joined, and a line says \
    that going straight from one to the next is right. null in `y` is a missing value and leaves a gap, and so does a jump. NaN is no \
    JSON. `scale` is linear or log. `columns` are read out with the point that is selected. What has `when` is there only for these \
    values of the parameters, which have to be in the list. A parameter begins at its `start`, the case you speak of. For values on a grid there is `surface` instead of `plot`: {\"x\":{\"label\":\
    \"strike\",\"unit\":\"USD\",\"values\":[...]},\"y\":{...},\"z\":{\"label\":\"...\",\"unit\":\"\"},\"grids\":[{\"values\":[[...]]}]} with \
    one row for each y and `when` where needed. Everything but `figure`, `static`, `source` and one of the two can be left out. At most \
    3 parameters, 64 series and 200000 numbers in 4 MB, and grids of 200 by 200. Labels are short, with units, and mathematics in them \
    stands between $.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Figure {
    figure: u32,
    #[serde(rename = "static")]
    picture: String,
    #[serde(default)]
    title: String,
    source: String,
    #[serde(default)]
    about: String,
    #[serde(default)]
    parameters: Vec<Parameter>,
    plot: Option<Plot>,
    surface: Option<Surface>,
    #[serde(default)]
    shown: Vec<Shown>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameter {
    name: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    unit: String,
    values: Vec<f64>,
    /// The one to begin with.
    start: Option<f64>,
}

type When = BTreeMap<String, f64>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plot {
    x: Axis,
    y: Axis,
    series: Vec<Series>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Axis {
    #[serde(default)]
    label: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    scale: Option<String>,
    #[serde(default)]
    values: Option<Vec<f64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Series {
    #[serde(default)]
    name: String,
    draw: Option<String>,
    x: Vec<f64>,
    y: Vec<Option<f64>>,
    #[serde(default)]
    when: When,
    #[serde(default)]
    columns: Vec<Column>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    label: String,
    #[serde(default)]
    unit: String,
    values: Vec<Option<f64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Surface {
    x: Axis,
    y: Axis,
    z: Axis,
    grids: Vec<Grid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grid {
    values: Vec<Vec<Option<f64>>>,
    #[serde(default)]
    when: When,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shown {
    label: String,
    tex: Option<String>,
    value: Option<String>,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    when: When,
}

fn fits(text: &str) -> bool {
    text.len() <= TEXT && !text.chars().any(char::is_control)
}

/// Whether a host can draw this. `kept` has the names of everything that the same program has left. Otherwise it says what is
/// wrong, for whoever has written the program.
pub fn check(file: impl Read, bytes: u64, kept: &[&str]) -> Result<(), String> {
    if bytes > LARGEST {
        return Err(format!("It has more than {} MB. Use fewer points.", LARGEST >> 20));
    }
    let mut text = String::new();
    file.take(LARGEST + 1).read_to_string(&mut text).map_err(|_| "It is no text in UTF-8.")?;
    let figure: Figure = serde_json::from_str(&text).map_err(|error| {
        let hint =
            if text.contains("NaN") || text.contains("Infinity") { " Write null for a missing value." } else { "" };
        format!("{error}.{hint}")
    })?;
    figure.check(kept)
}

impl Figure {
    fn check(&self, kept: &[&str]) -> Result<(), String> {
        if self.figure != 1 {
            return Err("`figure` has to be 1.".into());
        }
        if !kept.contains(&&*self.picture) || self.picture.ends_with(ENDING) {
            return Err("`static` has to be the name of the picture that the same program has kept.".into());
        }
        if !["observed", "estimated", "computed", "synthetic"].contains(&&*self.source) {
            return Err("`source` is observed, estimated, computed or synthetic.".into());
        }
        if !fits(&self.title) || self.about.len() > 4 * TEXT || self.about.chars().any(char::is_control) {
            return Err("`title` or `about` is too long or has more than one line.".into());
        }
        self.check_parameters()?;
        for one in &self.shown {
            if one.tex.is_some() == one.value.is_some() {
                return Err(format!("`{}` in `shown` has to have either `tex` or `value`.", one.label));
            }
            let text = one.tex.as_ref().or(one.value.as_ref()).map_or("", |text| text);
            if !fits(&one.label) || !fits(&one.unit) || text.len() > 8 * TEXT {
                return Err("Something in `shown` is too long.".into());
            }
            self.knows(&one.when)?;
        }
        if self.shown.len() > SHOWN {
            return Err(format!("There are more than {SHOWN} entries in `shown`."));
        }
        match (&self.plot, &self.surface) {
            (Some(plot), None) => self.check_plot(plot),
            (None, Some(surface)) => self.check_surface(surface),
            _ => Err("There has to be either `plot` or `surface`.".into()),
        }
    }

    fn check_parameters(&self) -> Result<(), String> {
        let names: HashSet<&str> = self.parameters.iter().map(|one| &*one.name).collect();
        if self.parameters.len() > PARAMETERS || names.len() != self.parameters.len() {
            return Err(format!("There can be up to {PARAMETERS} parameters, each with a name of its own."));
        }
        for one in &self.parameters {
            let is_sound = !one.name.is_empty() && fits(&one.name) && fits(&one.label) && fits(&one.unit);
            let is_ordered = one.values.windows(2).all(|two| two[0] < two[1]);
            if !is_sound || !is_ordered || !(1..=VALUES).contains(&one.values.len()) {
                return Err(format!("`{}` takes 1 to {VALUES} values, each greater than the one before.", one.name));
            }
            if one.start.is_some_and(|start| !one.values.contains(&start)) {
                return Err(format!("`start` of `{}` is none of its values.", one.name));
            }
        }
        Ok(())
    }

    fn knows(&self, when: &When) -> Result<(), String> {
        when.iter().try_for_each(|(name, value)| {
            let known = self.parameters.iter().find(|one| one.name == *name);
            match known.is_some_and(|one| one.values.contains(value)) {
                true => Ok(()),
                false => Err(format!("`when` has {name} = {value}, which is none of the values in `parameters`.")),
            }
        })
    }

    fn check_plot(&self, plot: &Plot) -> Result<(), String> {
        let logs = [&plot.x, &plot.y].map(|axis| axis.scale.as_deref() == Some("log"));
        for axis in [&plot.x, &plot.y] {
            let is_scale = matches!(axis.scale.as_deref(), None | Some("linear" | "log"));
            if !fits(&axis.label) || !fits(&axis.unit) || !is_scale || axis.values.is_some() {
                return Err("An axis of `plot` has a short `label`, a `unit` and a `scale`, linear or log.".into());
            }
        }
        if !(1..=SERIES).contains(&plot.series.len()) {
            return Err(format!("`plot` takes 1 to {SERIES} series."));
        }
        let mut numbers = 0;
        for one in &plot.series {
            let count = one.x.len();
            let about = |what: &str| Err(format!("The series `{}` {what}", one.name));
            if !fits(&one.name) || !matches!(one.draw.as_deref(), None | Some("line" | "points" | "both")) {
                return about("has to have a short name and `draw` as line, points or both.");
            }
            if count == 0 || count > POINTS || one.y.len() != count {
                return about(&format!("has to have as many `y` as `x`, and 1 to {POINTS} of them."));
            }
            if one.y.iter().all(Option::is_none) {
                return about("has only missing values.");
            }
            let is_positive = |value: &f64| *value > 0.0;
            if logs[0] && !one.x.iter().all(is_positive) || logs[1] && !one.y.iter().flatten().all(is_positive) {
                return about("has values that are not above 0, and its axis is logarithmic.");
            }
            let is_column = |column: &Column| column.values.len() == count && fits(&column.label) && fits(&column.unit);
            if one.columns.len() > COLUMNS || !one.columns.iter().all(is_column) {
                return about(&format!("can have up to {COLUMNS} columns, each as long as `x`."));
            }
            self.knows(&one.when)?;
            numbers += count * (2 + one.columns.len());
        }
        if numbers > NUMBERS { Err(format!("There are more than {NUMBERS} numbers.")) } else { Ok(()) }
    }

    fn check_surface(&self, surface: &Surface) -> Result<(), String> {
        let side = |axis: &Axis| axis.values.as_ref().filter(|all| (2..=LINES).contains(&all.len())).map(Vec::len);
        let is_ordered =
            |axis: &Axis| axis.values.iter().flatten().zip(axis.values.iter().flatten().skip(1)).all(|(a, b)| a < b);
        let all = [&surface.x, &surface.y, &surface.z];
        if !all.iter().all(|axis| fits(&axis.label) && fits(&axis.unit) && axis.scale.is_none()) {
            return Err("An axis of `surface` has a short `label` and a `unit`.".into());
        }
        let (Some(columns), Some(rows), None) = (side(&surface.x), side(&surface.y), &surface.z.values) else {
            return Err(format!("`x` and `y` of a surface take 2 to {LINES} `values` each, and `z` takes none."));
        };
        if !is_ordered(&surface.x) || !is_ordered(&surface.y) {
            return Err("The `values` of `x` and `y` have to grow from one to the next.".into());
        }
        let is_grid = |grid: &Grid| grid.values.len() == rows && grid.values.iter().all(|row| row.len() == columns);
        if surface.grids.is_empty() || !surface.grids.iter().all(is_grid) {
            return Err(format!(
                "Each of `grids` has to have {rows} rows, one for each y, with {columns} values each."
            ));
        }
        if surface.grids.iter().any(|grid| grid.values.iter().flatten().all(Option::is_none)) {
            return Err("One of `grids` has only missing values.".into());
        }
        surface.grids.iter().try_for_each(|grid| self.knows(&grid.when))?;
        match surface.grids.len() * rows * columns > NUMBERS {
            true => Err(format!("There are more than {NUMBERS} numbers.")),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn look(figure: &Value) -> Result<(), String> {
        let text = figure.to_string();
        check(text.as_bytes(), text.len() as u64, &["a.png", "a.figure.json"])
    }

    fn plot() -> Value {
        json!({"figure": 1, "static": "a.png", "source": "computed", "parameters": [{"name": "n", "values": [1, 3]}],
            "plot": {"x": {"label": "$x$"}, "y": {"scale": "log"}, "series": [
                {"name": "a", "x": [0, 1, 2], "y": [1, null, 2.5], "when": {"n": 3},
                    "columns": [{"label": "error", "values": [0, null, 1e-9]}]}]},
            "shown": [{"label": "$P_n$", "tex": "x", "when": {"n": 1}}]})
    }

    fn surface() -> Value {
        json!({"figure": 1, "static": "a.png", "source": "synthetic", "surface": {"x": {"values": [1, 2, 3]},
            "y": {"values": [0.5, 1]}, "z": {"label": "$z$"}, "grids": [{"values": [[1, 2, 3], [4, null, 6]]}]}})
    }

    #[test]
    fn what_a_host_can_draw_passes() {
        assert_eq!(look(&plot()), Ok(()));
        assert_eq!(look(&surface()), Ok(()));
    }

    #[test]
    fn what_is_wrong_is_said() {
        let mut wrong = Vec::new();
        let mut change = |mut figure: Value, at: &str, value: Value, says: &'static str| {
            *figure.pointer_mut(at).unwrap() = value;
            wrong.push((figure, says));
        };
        change(plot(), "/figure", json!(2), "has to be 1");
        change(plot(), "/static", json!("b.png"), "the same program has kept");
        change(plot(), "/static", json!("a.figure.json"), "the same program has kept");
        change(plot(), "/source", json!("real"), "observed, estimated");
        change(plot(), "/plot/series/0/y", json!([1, 2]), "as many `y` as `x`");
        change(plot(), "/plot/series/0/y", json!([1, 2, 0]), "logarithmic");
        change(plot(), "/plot/series/0/y", json!([null, null, null]), "only missing values");
        change(plot(), "/plot/series/0/when", json!({"n": 2}), "none of the values");
        change(plot(), "/plot/series/0/when", json!({"m": 1}), "none of the values");
        change(plot(), "/plot/series/0/columns/0/values", json!([1]), "as long as `x`");
        change(plot(), "/plot/series", json!([]), "1 to 64 series");
        change(plot(), "/plot/x", json!({"script": "alert(1)"}), "unknown field");
        change(plot(), "/parameters/0/values", json!([3, 1]), "greater than the one before");
        change(plot(), "/parameters/0", json!({"name": "n", "values": [1, 3], "start": 2}), "none of its values");
        change(plot(), "/shown/0", json!({"label": "a"}), "either `tex` or `value`");
        change(plot(), "/shown/0/label", json!("x".repeat(401)), "too long");
        change(surface(), "/surface/x/values", json!([1, 1, 3]), "have to grow");
        change(surface(), "/surface/grids/0/values", json!([[1, 2, 3]]), "2 rows");
        for (figure, says) in wrong {
            let said = look(&figure).unwrap_err();
            assert!(said.contains(says), "{said}");
        }
        let mut both = plot();
        both["surface"] = surface()["surface"].clone();
        assert!(look(&both).unwrap_err().contains("either `plot` or `surface`"));
        let text = plot().to_string().replace("2.5", "NaN");
        let said = check(text.as_bytes(), text.len() as u64, &["a.png"]).unwrap_err();
        assert!(said.contains("null for a missing value"), "{said}");
        assert!(check(&b"{}"[..], LARGEST + 1, &[]).unwrap_err().contains("4 MB"));
    }

    #[test]
    fn the_example_on_the_protocol_page_is_right() {
        let page = include_str!("../docs/protocol.md").replace("\r\n", "\n");
        let from = page.find("{\"figure\": 1").unwrap();
        let text = &page[from..from + page[from..].find("\n```").unwrap()];
        assert_eq!(check(text.as_bytes(), text.len() as u64, &["sine.png"]), Ok(()));
    }

    /// Whoever follows the note gets something that passes.
    #[test]
    fn the_example_in_the_note_is_right() {
        let (from, to) = (NOTE.find("{\"figure\"").unwrap(), NOTE.find(". `source` is").unwrap());
        let figure: Value = serde_json::from_str(&NOTE[from..to].replace("NAME", "a")).unwrap();
        assert_eq!(look(&figure), Ok(()));
    }
}
