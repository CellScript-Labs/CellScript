// SPDX-License-Identifier: MIT
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dest = env::args().nth(1).ok_or("pass a new output directory and pipe in project-relative paths")?;
    let mut failed = false;
    for line in io::stdin().lock().lines() {
        let file = line?;
        let path = Path::new(&file);
        if !path.components().all(|c| matches!(c, Component::Normal(_)))
            || path.extension().is_none_or(|x| x != "cell")
            || file.contains('\t')
        {
            return Err(format!("unsupported source path {file}").into());
        }
        let source = fs::read_to_string(path)?;
        match migrate(&file, &source) {
            Ok(output) => {
                let target = Path::new(&dest).join(path);
                fs::create_dir_all(target.parent().unwrap())?;
                if target.exists() {
                    if fs::read_to_string(&target)? != output {
                        return Err(format!("refusing to overwrite {}", target.display()).into());
                    }
                } else {
                    fs::write(target, output)?;
                }
            }
            Err(error) => {
                eprintln!("{file}\t{error}");
                failed = true;
            }
        }
    }
    if failed {
        return Err("unresolved inputs, output is incomplete".into());
    }
    Ok(())
}
