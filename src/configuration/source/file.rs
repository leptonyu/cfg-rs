//! File config source.
use std::{
    marker::PhantomData,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{ConfigError, Mutex, err::ConfigLock};

use super::super::HashSource;
use super::{ConfigSource, ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser};

/// FileLoader
#[derive(Debug)]
pub(crate) struct FileLoader<L: ConfigSourceParser> {
    name: String,
    path: PathBuf,
    ext: bool,
    required: bool,
    modified: Mutex<Option<SystemTime>>,
    _data: PhantomData<L>,
}

fn modified_time(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|a| a.modified()).ok()
}

impl<L: ConfigSourceParser> FileLoader<L> {
    #[allow(dead_code)]
    pub(crate) fn new(path: PathBuf, required: bool, ext: bool) -> Self {
        Self {
            name: format!(
                "file:{}.[{}]",
                path.display(),
                L::file_extensions().join(",")
            ),
            modified: Mutex::new(modified_time(&path)),
            path,
            ext,
            required,
            _data: PhantomData,
        }
    }
}

fn load_path<L: ConfigSourceParser>(
    path: PathBuf,
    flag: &mut bool,
    builder: &mut ConfigSourceBuilder<'_>,
) -> Result<(), ConfigError> {
    if path.exists() {
        *flag = false;
        let c = std::fs::read_to_string(&path).map_err(ConfigError::from_cause)?;
        L::parse_source(&c)?.convert_source(builder)?;
    }
    Ok(())
}

impl<L: ConfigSourceParser> ConfigSource for FileLoader<L> {
    fn name(&self) -> &str {
        &self.name
    }

    fn load(&self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        let mut flag = self.required;
        if self.ext {
            load_path::<L>(self.path.clone(), &mut flag, builder)?;
        } else {
            for ext in L::file_extensions() {
                let mut path = self.path.clone();
                path.set_extension(ext);
                load_path::<L>(path, &mut flag, builder)?;
            }
        }
        if flag {
            return Err(ConfigError::ConfigFileNotExists(self.path.clone()));
        }
        Ok(())
    }

    fn allow_refresh(&self) -> bool {
        true
    }

    fn refreshable(&self) -> Result<bool, ConfigError> {
        let time = modified_time(&self.path);
        let mut g = self.modified.lock_c()?;
        let flag = time == *g;
        *g = time;
        Ok(!flag)
    }
}

#[doc(hidden)]
pub fn inline_source_config<S: ConfigSourceParser>(
    name: String,
    content: &'static str,
) -> Result<HashSource, ConfigError> {
    let v = S::parse_source(content)?;
    let mut m = HashSource::new(name);
    v.convert_source(&mut m.prefixed())?;
    Ok(m)
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod test {
    use std::{fs::File, io::Write, path::PathBuf};

    use crate::{
        ConfigError, Configuration,
        source::{ConfigSource, ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser},
    };

    use super::FileLoader;

    struct Temp;

    impl ConfigSourceAdaptor for Temp {
        fn convert_source(self, _: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            Ok(())
        }
    }
    impl ConfigSourceParser for Temp {
        type Adaptor = Temp;

        fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError> {
            Ok(Temp)
        }

        fn file_extensions() -> Vec<&'static str> {
            vec!["tmp"]
        }
    }

    #[test]
    fn refresh_file_test() -> Result<(), ConfigError> {
        let path: PathBuf = "target/file_2.tmp".into();
        let mut f = File::create(&path).map_err(ConfigError::from_cause)?;
        let config = <FileLoader<Temp>>::new(path.clone(), false, true);
        assert!(!config.refreshable()?);
        update_file(&mut f)?;
        assert!(config.refreshable()?);
        std::fs::remove_file(path).map_err(ConfigError::from_cause)?;
        Ok(())
    }

    fn update_file(f: &mut File) -> Result<(), ConfigError> {
        let last = f
            .metadata()
            .map_err(ConfigError::from_cause)?
            .modified()
            .map_err(ConfigError::from_cause)?;
        let mut i = 0;
        while last
            == f.metadata()
                .map_err(ConfigError::from_cause)?
                .modified()
                .map_err(ConfigError::from_cause)?
        {
            i += 1;
            println!("Round: {}", i);
            f.write_all(b"hello").map_err(ConfigError::from_cause)?;
            f.flush().map_err(ConfigError::from_cause)?;
            std::thread::sleep(std::time::Duration::new(0, 1000000));
        }
        Ok(())
    }

    #[test]
    fn refresh_test() -> Result<(), ConfigError> {
        let path: PathBuf = "target/file.tmp".into();
        let mut f = File::create(&path).map_err(ConfigError::from_cause)?;
        let mut config = Configuration::builder()
            .source(<FileLoader<Temp>>::new(path.clone(), false, true))
            .build()?;
        assert!(!config.refresh()?);
        update_file(&mut f)?;
        assert!(config.refresh()?);
        std::fs::remove_file(path).map_err(ConfigError::from_cause)?;
        Ok(())
    }

    #[test]
    fn inline_source_config_success() {
        // Use the Temp parser; the content does not matter
        let result = super::inline_source_config::<Temp>("inline".to_string(), "abc");
        assert!(result.is_ok());
        let hs = result.unwrap();
        assert_eq!(hs.name(), "inline");
    }

    #[test]
    fn inline_source_config_parse_error() {
        struct Bad;
        impl ConfigSourceAdaptor for Bad {
            fn convert_source(self, _: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
                Ok(())
            }
        }
        impl ConfigSourceParser for Bad {
            type Adaptor = Bad;
            fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError> {
                Err(ConfigError::ConfigParseError(
                    "bad".to_string(),
                    "fail".to_string(),
                ))
            }
            fn file_extensions() -> Vec<&'static str> {
                vec!["bad"]
            }
        }
        let result = super::inline_source_config::<Bad>("bad".to_string(), "abc");
        assert!(matches!(result, Err(ConfigError::ConfigParseError(_, _))));
    }

    #[test]
    fn file_loader_load_required_not_exists() {
        // required=true plus a missing file must return ConfigFileNotExists
        let path: PathBuf = "target/not_exist_file.tmp".into();
        let loader = <FileLoader<Temp>>::new(path.clone(), true, true);
        let mut hash_source = crate::configuration::HashSource::new("test");
        let mut builder = hash_source.prefixed();
        let result = loader.load(&mut builder);
        assert!(matches!(result, Err(ConfigError::ConfigFileNotExists(p)) if p == path));
    }

    #[test]
    fn file_loader_load_ext_false_all_exts() {
        // ext=false must try every known extension
        let path: PathBuf = "target/file_multi_ext".into();
        // Create a file carrying the .tmp extension
        let mut file_path = path.clone();
        file_path.set_extension("tmp");
        let mut f = File::create(&file_path).unwrap();
        f.write_all(b"abc").unwrap();
        f.flush().unwrap();

        let mut hash_source = crate::configuration::HashSource::new("test");
        let mut builder = hash_source.prefixed();
        // Build the loader
        let loader = <FileLoader<Temp>>::new(path.clone(), true, false);
        // Loading must succeed (the flag flips to false, no error)
        let result = loader.load(&mut builder);
        assert!(result.is_ok());
        assert!(result.is_ok());

        std::fs::remove_file(file_path).unwrap();
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg(test)]
mod extra_tests {
    use super::*;
    use crate::configuration::HashSource;
    use crate::{
        Configuration,
        source::{ConfigSourceAdaptor, ConfigSourceBuilder, ConfigSourceParser},
    };

    struct ValueParser;

    impl ConfigSourceAdaptor for ValueParser {
        fn convert_source(self, builder: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            builder.set("from_file", "yes");
            Ok(())
        }
    }

    impl ConfigSourceParser for ValueParser {
        type Adaptor = ValueParser;

        fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError> {
            Ok(ValueParser)
        }

        fn file_extensions() -> Vec<&'static str> {
            vec!["val"]
        }
    }

    struct BadParser;

    impl ConfigSourceAdaptor for BadParser {
        fn convert_source(self, _: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            Ok(())
        }
    }

    impl ConfigSourceParser for BadParser {
        type Adaptor = BadParser;

        fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError> {
            Err(ConfigError::ConfigParseError(
                "bad".to_string(),
                "parse failed".to_string(),
            ))
        }

        fn file_extensions() -> Vec<&'static str> {
            vec!["bad"]
        }
    }

    struct BadAdaptor;

    impl ConfigSourceAdaptor for BadAdaptor {
        fn convert_source(self, _: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
            Err(ConfigError::LockPoisoned)
        }
    }

    impl ConfigSourceParser for BadAdaptor {
        type Adaptor = BadAdaptor;

        fn parse_source(_: &str) -> Result<Self::Adaptor, ConfigError> {
            Ok(BadAdaptor)
        }

        fn file_extensions() -> Vec<&'static str> {
            vec!["badap"]
        }
    }

    #[test]
    fn name_and_refresh_capability() {
        let loader = <FileLoader<ValueParser>>::new("target/name.val".into(), false, true);
        let name = loader.name();
        assert!(name.starts_with("file:"), "unexpected: {name}");
        assert!(name.contains("name.val"), "unexpected: {name}");
        assert!(name.ends_with(".[val]"), "unexpected: {name}");
        assert!(loader.allow_refresh());
    }

    #[test]
    fn optional_missing_file_is_not_an_error() {
        let path = "target/no_such_value.val";
        let _ = std::fs::remove_file(path);
        let loader = <FileLoader<ValueParser>>::new(path.into(), false, true);

        let mut source = HashSource::new("test");
        let mut builder = source.prefixed();
        loader.load(&mut builder).unwrap();
        assert_eq!(builder.count(), 0);
    }

    #[test]
    fn required_missing_file_is_an_error() {
        let path = PathBuf::from("target/no_such_required.val");
        let _ = std::fs::remove_file(&path);
        let loader = <FileLoader<ValueParser>>::new(path.clone(), true, true);

        let mut source = HashSource::new("test");
        let mut builder = source.prefixed();
        match loader.load(&mut builder) {
            Err(ConfigError::ConfigFileNotExists(missing)) => assert_eq!(missing, path),
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn existing_file_is_parsed_and_loaded() {
        let path = "target/value_parser_file.val";
        std::fs::write(path, "content").unwrap();
        let config = Configuration::builder()
            .source(<FileLoader<ValueParser>>::new(path.into(), true, true))
            .build()
            .unwrap();
        assert_eq!(config.get::<String>("from_file").unwrap(), "yes");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn parse_errors_are_propagated() {
        let path = "target/bad_parser_file.bad";
        std::fs::write(path, "content").unwrap();
        let result = Configuration::builder()
            .source(<FileLoader<BadParser>>::new(path.into(), true, true))
            .build();
        match result {
            Err(ConfigError::ConfigParseError(key, _)) => assert_eq!(key, "bad"),
            Ok(_) => panic!("expected a parse error"),
            Err(other) => panic!("unexpected error: {:?}", other),
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn adaptor_errors_are_propagated() {
        let path = "target/bad_adaptor_file.badap";
        std::fs::write(path, "content").unwrap();
        let result = Configuration::builder()
            .source(<FileLoader<BadAdaptor>>::new(path.into(), true, true))
            .build();
        assert!(matches!(result, Err(ConfigError::LockPoisoned)));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refreshable_detects_new_files() {
        let path = "target/refreshable_new.val";
        let _ = std::fs::remove_file(path);
        let loader = <FileLoader<ValueParser>>::new(path.into(), false, true);
        assert!(!loader.refreshable().unwrap());

        std::fs::write(path, "content").unwrap();
        assert!(loader.refreshable().unwrap());
        assert!(!loader.refreshable().unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn extension_less_path_tries_every_known_extension() {
        let path = "target/multi_file_lookup";
        let file = "target/multi_file_lookup.val";
        std::fs::write(file, "content").unwrap();

        let loader = <FileLoader<ValueParser>>::new(path.into(), true, false);
        let mut source = HashSource::new("test");
        let mut builder = source.prefixed();
        loader.load(&mut builder).unwrap();
        assert_eq!(builder.count(), 1);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn extension_less_missing_file_reports_the_original_path() {
        let path = PathBuf::from("target/no_multi_file_lookup");
        let _ = std::fs::remove_file(&path);
        let loader = <FileLoader<ValueParser>>::new(path.clone(), true, false);

        let mut source = HashSource::new("test");
        let mut builder = source.prefixed();
        match loader.load(&mut builder) {
            Err(ConfigError::ConfigFileNotExists(missing)) => assert_eq!(missing, path),
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn inline_source_config_propagates_convert_errors() {
        match inline_source_config::<BadAdaptor>("inline".to_string(), "content") {
            Err(ConfigError::LockPoisoned) => {}
            other => panic!("unexpected result: {:?}", other.map(|_| ())),
        }
    }
}
