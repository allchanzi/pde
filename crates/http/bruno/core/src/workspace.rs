//! One root of Bruno collections as the CLI and API use it: load fresh from disk per
//! operation, select a collection and environment, then prepare or send requests.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow, bail};

use crate::bruno::{self, Collection, Environment, Request};
use crate::bruno_cli::{self, Client};
use crate::collections::{apply_user_config, find_request};
use crate::environments;
use crate::isolated::Isolation;
use crate::secret_map::{self, Binding};
use crate::send::{self, Context};
use crate::{Runner, variables};

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub runner: Runner,
    pub client: Option<Client>,
    /// Which runner is in use, e.g. `Bruno CLI 2.x` or `native runner`.
    pub status: String,
    /// `~/.config/rtui/config.yaml`; tests point it elsewhere.
    pub config_path: Option<PathBuf>,
    pub isolation: Isolation,
}

/// A collection with an active environment, its mapping applied, and session values.
#[derive(Debug, Clone)]
pub struct Selection {
    pub collection: Collection,
    pub environment: Option<usize>,
    pub bindings: BTreeMap<String, Binding>,
    pub overrides: HashMap<String, String>,
    /// Mapping sources that could not be listed.
    pub warnings: Vec<String>,
}

impl Workspace {
    pub fn open(root: PathBuf, runner: Runner, options: bruno_cli::Options) -> Result<Self> {
        let (client, status) = send::detect_client(runner, options)?;
        Ok(Self {
            root,
            runner,
            client,
            status,
            config_path: secret_map::user_config_path(),
            isolation: Isolation::current(),
        })
    }

    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut collections = bruno::discover(&self.root)?;
        apply_user_config(&mut collections, self.config_path.as_deref()).map_err(|e| anyhow!(e))?;
        Ok(collections)
    }

    pub fn collection(&self, name: &str) -> Result<Collection> {
        self.collections()?
            .into_iter()
            .find(|collection| collection.name == name)
            .with_context(|| format!("no collection named {name:?}"))
    }

    pub fn select(
        &self,
        collection: &str,
        environment: Option<&str>,
        overrides: HashMap<String, String>,
    ) -> Result<Selection> {
        let mut collection = self.collection(collection)?;
        let (mut index, mut bindings, mut warnings) = (None, BTreeMap::new(), Vec::new());
        if let Some(name) = environment {
            index = Some(
                collection
                    .environments
                    .iter()
                    .position(|environment| environment.name == name)
                    .with_context(|| format!("no environment named {name:?}"))?,
            );
            let mapping = collection.secrets.mapping(name);
            (bindings, warnings) = environments::resolve_bindings(&mapping, &self.isolation);
            environments::apply_bindings(&mut collection.secrets, &bindings);
        }
        Ok(Selection {
            collection,
            environment: index,
            bindings,
            overrides,
            warnings,
        })
    }

    /// Prepare a send; `confirmed` must be true for `danger` environments.
    pub fn plan_send(
        &self,
        selection: &Selection,
        request: &str,
        confirmed: bool,
    ) -> Result<send::Job> {
        if !confirmed && send::needs_confirmation(&selection.collection, selection.environment()) {
            bail!(
                "environment {:?} is marked danger: confirm the send",
                selection
                    .environment()
                    .map_or("", |environment| &environment.name)
            );
        }
        let request = selection.request(request)?;
        match send::plan(
            &selection.context(),
            request,
            false,
            self.runner,
            self.client.as_ref(),
        ) {
            send::Outcome::Ready(job) => Ok(job),
            send::Outcome::Rejected(reason) => bail!(reason),
            send::Outcome::Missing(missing) => bail!(
                "missing variables: {} (give them values with --var NAME=VALUE or `vars`)",
                missing
                    .iter()
                    .map(|var| var.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

impl Selection {
    pub fn environment(&self) -> Option<&Environment> {
        self.environment
            .and_then(|index| self.collection.environments.get(index))
    }

    pub fn context(&self) -> Context<'_> {
        Context {
            collection: &self.collection,
            environment: self.environment(),
            overrides: &self.overrides,
            bindings: &self.bindings,
        }
    }

    pub fn request(&self, id: &str) -> Result<Request> {
        find_request(&self.collection, id)
            .cloned()
            .with_context(|| format!("no request {id:?} in {}", self.collection.name))
    }

    /// Values to mask in anything shown: `.env`, mapped plain values, secret vars.
    pub fn secret_values(&self) -> Vec<String> {
        variables::secret_values(&self.collection, self.environment(), &self.overrides)
    }

    /// The request's variables with secret values masked.
    pub fn variables(&self, request: &Request) -> Vec<variables::Entry> {
        let context =
            bruno::VarContext::build(&self.collection, self.environment(), &self.overrides);
        variables::request_variables(request, &context)
            .into_iter()
            .map(|entry| variables::Entry {
                value: if entry.secret && !entry.value.is_empty() {
                    "********".into()
                } else {
                    entry.value
                },
                ..entry
            })
            .collect()
    }
}
