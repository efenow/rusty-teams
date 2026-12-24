//! `teams-probe edu`: a read-only check of what the education APIs give the signed-in account.
//!
//! Prints scope names, HTTP status codes, error codes, enum values and counts. Never a token,
//! a name, an id of the user, a class, an assignment or a file, and never content. The one
//! exception is the Assignments app's Entra client id, which is Microsoft's and the same in
//! every tenant. Every request is a GET or a token refresh; nothing is created or changed.

use std::collections::BTreeMap;

use base64::Engine;
use serde_json::Value;
use session::{App, NestedApp, Request, Scope, Session};

const GRAPH: &str = "https://graph.microsoft.com";
const ASSIGNMENTS_APP: &str = "66aeee93-507d-479a-a3ef-8f494af43945";
/// Broker redirect Teams web uses for nested apps (as in `chatsvc::copilot`).
const BROKER_REDIRECT: &str = "https://teams.cloud.microsoft/v2/authv2";
const NESTED_REDIRECTS: [&str; 2] = [
    "brk-multihub://assignments.onenote.com",
    "brk-multihub://teams.cloud.microsoft",
];
const EDU_SCOPES: [&str; 14] = [
    "EduAssignments.ReadBasic",
    "EduAssignments.Read",
    "EduAssignments.ReadWriteBasic",
    "EduAssignments.ReadWrite",
    "EduRoster.ReadBasic",
    "EduRoster.Read",
    "EduCurricula.Read",
    "EduCurricula.ReadWrite",
    "EduAdministration.Read",
    "Files.ReadWrite.All",
    "Sites.ReadWrite.All",
    "AppCatalog.Read.All",
    "TeamsAppInstallation.ReadForUser",
    "Team.ReadBasic.All",
];
const ASSIGNMENTS_API: &str = "api://8f348934-64be-4bb2-bc16-c54c96789f43";
const ASSIGNMENTS_SERVICE: &str = "https://assignments.onenote.com";
const ASSIGNMENT_FIELDS: &str = "id,classId,status,dueDateTime,closeDateTime,allowLateSubmissions,allowStudentsToAddResourcesToSubmission";
const MAX_PAGES: usize = 5;
const MAX_TEAMS: usize = 60;
const SAMPLE_ASSIGNMENTS: usize = 3;
const PREFER_ALL_STATES: (&str, &str) = ("Prefer", "include-unknown-enum-members");

pub struct Options {
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
}

pub async fn run(session: &Session, options: Options) {
    println!("== a. Graph with the Teams web client's token");
    let teams_scope = Scope::graph(".default");
    if report_scopes(session, &teams_scope).await {
        Probe::new(session, teams_scope.clone()).read_all().await;
    }

    println!("\n== b. Assignments app ({ASSIGNMENTS_APP}): manifest and nested-app token");
    let probe = Probe::new(session, teams_scope);
    let mut client_ids = probe.assignments_client_ids().await;
    if let Some(client_id) = options.client_id {
        client_ids.insert(0, client_id);
    }
    client_ids.dedup();
    if client_ids.is_empty() {
        println!("no client id found; pass --client-id to try one");
    }
    let redirects: Vec<String> = match options.redirect_uri {
        Some(redirect) => vec![redirect],
        None => NESTED_REDIRECTS.iter().map(|uri| uri.to_string()).collect(),
    };
    'apps: for client_id in client_ids {
        for redirect in &redirects {
            println!("nested app {client_id} with redirect {redirect}");
            let app = NestedApp {
                client_id: Box::leak(client_id.clone().into_boxed_str()),
                redirect_uri: Box::leak(redirect.clone().into_boxed_str()),
                broker_redirect_uri: BROKER_REDIRECT,
            };
            let scope = Scope::graph(".default").for_nested_app(app);
            if report_scopes(session, &scope).await {
                Probe::new(session, scope).read_all().await;
                break 'apps;
            }
        }
    }

    println!("\n== c. Assignments web app hosted in a tab");
    probe.assignments_hosting().await;

    println!("\n== d. Assignments service ({ASSIGNMENTS_SERVICE}) with the Assignments SSO token");
    Probe::service(session).read_all().await;
}

/// Prints the Graph scopes of a fresh token for `scope`; false when there is no token.
async fn report_scopes(session: &Session, scope: &Scope) -> bool {
    match session.access_token(App::Teams, scope, true).await {
        Ok(token) => {
            let scopes = scopes_of(&token);
            drop(token);
            println!("token: {} scopes", scopes.len());
            for wanted in EDU_SCOPES {
                let mark = if scopes.iter().any(|scope| scope == wanted) {
                    "granted"
                } else {
                    "-"
                };
                println!("  {wanted:<34} {mark}");
            }
            let others: Vec<&str> = scopes
                .iter()
                .map(String::as_str)
                .filter(|scope| !EDU_SCOPES.contains(scope))
                .collect();
            println!("  other scopes: {}", others.join(" "));
            true
        }
        Err(error) => {
            println!("no token: {}", error_code(&error.to_string()));
            false
        }
    }
}

/// The `scp` claim of a JWT access token, split into scope names.
fn scopes_of(token: &str) -> Vec<String> {
    let payload = token.split('.').nth(1).unwrap_or_default();
    let claims: Value = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let mut scopes: Vec<String> = claims
        .get("scp")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(' ')
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
        .collect();
    scopes.sort();
    scopes
}

/// Only the machine-readable part of an error: AADSTS codes, OAuth error names, or "error".
/// Sign-in errors can name the tenant, so their text is never printed.
fn error_code(text: &str) -> String {
    let codes: Vec<&str> = text
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .filter(|word| {
            word.starts_with("AADSTS")
                || matches!(
                    *word,
                    "invalid_grant"
                        | "invalid_client"
                        | "invalid_request"
                        | "invalid_scope"
                        | "unauthorized_client"
                        | "interaction_required"
                        | "consent_required"
                )
        })
        .collect();
    if codes.is_empty() {
        if text.contains("not granted") {
            "scope not granted".to_owned()
        } else {
            "error".to_owned()
        }
    } else {
        codes.join(" ")
    }
}

struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn items(&self) -> Vec<Value> {
        self.body
            .get("value")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// Status plus the Graph error code when there is one, e.g. `403 AccessDenied`.
    fn summary(&self) -> String {
        match self.body.pointer("/error/code").and_then(Value::as_str) {
            Some(code) if !self.ok() => format!("{} {code}", self.status),
            _ => self.status.to_string(),
        }
    }
}

struct Probe<'a> {
    session: &'a Session,
    scope: Scope,
    /// Education API roots: Graph's `education` or the Assignments service's `edu`.
    v1: String,
    beta: String,
}

impl<'a> Probe<'a> {
    fn new(session: &'a Session, scope: Scope) -> Self {
        Probe {
            session,
            scope,
            v1: format!("{GRAPH}/v1.0/education"),
            beta: format!("{GRAPH}/beta/education"),
        }
    }

    /// The Assignments service with the Assignments app's Teams SSO token; drive URLs keep Graph.
    fn service(session: &'a Session) -> Self {
        Probe {
            session,
            scope: Scope::new(ASSIGNMENTS_API, ".default"),
            v1: format!("{ASSIGNMENTS_SERVICE}/api/v1.0/edu"),
            beta: format!("{ASSIGNMENTS_SERVICE}/api/beta/edu"),
        }
    }

    fn scope_for(&self, url: &str) -> Scope {
        if url.starts_with(GRAPH) && !self.v1.starts_with(GRAPH) {
            Scope::graph(".default")
        } else {
            self.scope.clone()
        }
    }

    async fn get(&self, url: &str, headers: &[(&str, &str)]) -> Answer {
        let mut request = Request::get(url);
        request.headers = headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        // `batch`, not `send`: `send` turns 4xx into an error and the status would be lost.
        match self.session.batch(&[request], &self.scope_for(url)).await {
            Ok(mut responses) if !responses.is_empty() => {
                let response = responses.remove(0);
                Answer {
                    status: response.status,
                    body: response.body,
                }
            }
            Ok(_) => Answer {
                status: 0,
                body: Value::Null,
            },
            Err(error) => {
                println!("  (request failed: {})", error_code(&error.to_string()));
                Answer {
                    status: 0,
                    body: Value::Null,
                }
            }
        }
    }

    /// Follows `@odata.nextLink` for up to [`MAX_PAGES`] pages.
    async fn get_all(&self, url: &str, headers: &[(&str, &str)]) -> (Answer, Vec<Value>) {
        let first = self.get(url, headers).await;
        let mut items = first.items();
        let mut next = next_link(&first.body);
        let mut pages = 1;
        // Only the query of a next link is used, so the token stays with the asked host.
        let page_of = |link: String| {
            let query = link.split_once('?')?.1;
            Some(format!("{}?{query}", url.split('?').next()?))
        };
        while let Some(link) = next.filter(|_| pages < MAX_PAGES).and_then(page_of) {
            let page = self.get(&link, headers).await;
            items.extend(page.items());
            next = next_link(&page.body);
            pages += 1;
        }
        (first, items)
    }

    async fn read_all(&self) {
        if self.v1.starts_with(GRAPH) {
            self.read_team_types().await;
        }
        self.read_role().await;
        let classes = self.read_classes().await;
        let assignments = self.read_assignments(&classes).await;
        for (class_id, assignment_id) in assignments.iter().take(SAMPLE_ASSIGNMENTS) {
            self.read_assignment(class_id, assignment_id).await;
        }
        if let Some(class_id) = classes.first() {
            self.read_class_extras(class_id).await;
        }
        let rubrics = self
            .get(&format!("{}/me/rubrics?$select=id", self.v1), &[])
            .await;
        println!(
            "GET education/me/rubrics: {} ({} items)",
            rubrics.summary(),
            rubrics.items().len()
        );
        let reflect = self
            .get(
                &format!("{}/reports/reflectCheckInResponses?$top=1", self.beta),
                &[],
            )
            .await;
        println!(
            "GET beta education/reports/reflectCheckInResponses: {}",
            reflect.summary()
        );
    }

    async fn read_role(&self) {
        let me = self
            .get(&format!("{}/me?$select=primaryRole", self.v1), &[])
            .await;
        let role = me
            .body
            .get("primaryRole")
            .and_then(Value::as_str)
            .unwrap_or("-");
        println!("GET education/me: {} primaryRole={role}", me.summary());
        let licenses = self
            .get(
                &format!("{GRAPH}/v1.0/me/licenseDetails?$select=skuPartNumber"),
                &[],
            )
            .await;
        let skus: Vec<String> = licenses
            .items()
            .iter()
            .filter_map(|sku| {
                sku.get("skuPartNumber")?
                    .as_str()
                    .map(str::to_ascii_uppercase)
            })
            .collect();
        let count = |marker: &str| skus.iter().filter(|sku| sku.contains(marker)).count();
        println!(
            "GET me/licenseDetails: {} ({} licenses, {} EDU, {} STU, {} FAC)",
            licenses.summary(),
            skus.len(),
            count("EDU"),
            count("STU"),
            count("FAC")
        );
    }

    async fn read_team_types(&self) {
        let (answer, teams) = self
            .get_all(&format!("{GRAPH}/v1.0/me/joinedTeams?$select=id"), &[])
            .await;
        println!(
            "GET me/joinedTeams: {} ({} teams)",
            answer.summary(),
            teams.len()
        );
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        for team in teams.iter().take(MAX_TEAMS) {
            let Some(id) = team.get("id").and_then(Value::as_str) else {
                continue;
            };
            let detail = self
                .get(
                    &format!("{GRAPH}/v1.0/teams/{id}?$select=specialization"),
                    &[],
                )
                .await;
            let kind = match detail.body.get("specialization").and_then(Value::as_str) {
                Some(kind) if detail.ok() => kind.to_owned(),
                _ => format!("status {}", detail.summary()),
            };
            *kinds.entry(kind).or_default() += 1;
        }
        println!("  team specialization: {}", tally(&kinds));
    }

    async fn read_classes(&self) -> Vec<String> {
        let (answer, classes) = self
            .get_all(&format!("{}/me/classes?$select=id", self.v1), &[])
            .await;
        println!(
            "GET education/me/classes: {} ({} classes)",
            answer.summary(),
            classes.len()
        );
        let taught = self
            .get(&format!("{}/me/taughtClasses?$select=id", self.v1), &[])
            .await;
        println!(
            "GET education/me/taughtClasses: {} ({} classes)",
            taught.summary(),
            taught.items().len()
        );
        classes
            .iter()
            .filter_map(|class| class.get("id")?.as_str().map(str::to_owned))
            .collect()
    }

    /// Returns (class id, assignment id) pairs, assigned ones first.
    async fn read_assignments(&self, classes: &[String]) -> Vec<(String, String)> {
        let url = format!("{}/me/assignments?$select={ASSIGNMENT_FIELDS}", self.v1);
        let (answer, mut assignments) = self.get_all(&url, &[PREFER_ALL_STATES]).await;
        println!(
            "GET education/me/assignments: {} ({} assignments)",
            answer.summary(),
            assignments.len()
        );
        if !answer.ok() {
            for class_id in classes {
                let url = format!(
                    "{}/classes/{class_id}/assignments?$select={ASSIGNMENT_FIELDS}",
                    self.v1
                );
                let (answer, mut found) = self.get_all(&url, &[PREFER_ALL_STATES]).await;
                println!(
                    "GET classes/{{id}}/assignments: {} ({} assignments)",
                    answer.summary(),
                    found.len()
                );
                for assignment in &mut found {
                    if let Some(fields) = assignment.as_object_mut() {
                        fields
                            .entry("classId")
                            .or_insert_with(|| Value::String(class_id.clone()));
                    }
                }
                assignments.extend(found);
            }
        }
        let now = chrono::Utc::now();
        let mut statuses = BTreeMap::new();
        let mut flags = BTreeMap::new();
        for assignment in &assignments {
            let status = assignment
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("-");
            *statuses.entry(status.to_owned()).or_default() += 1;
            let time = |key: &str| {
                assignment
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            };
            for (flag, set) in [
                (
                    "studentsCanAddWork",
                    assignment.get("allowStudentsToAddResourcesToSubmission")
                        == Some(&Value::Bool(true)),
                ),
                (
                    "lateAllowed",
                    assignment.get("allowLateSubmissions") == Some(&Value::Bool(true)),
                ),
                ("pastDue", time("dueDateTime").is_some_and(|due| due < now)),
                (
                    "closed",
                    time("closeDateTime").is_some_and(|close| close < now),
                ),
                ("hasCloseDate", time("closeDateTime").is_some()),
            ] {
                if set {
                    *flags.entry(flag.to_owned()).or_default() += 1;
                }
            }
        }
        println!("  status: {}", tally(&statuses));
        println!("  flags: {}", tally(&flags));
        let beta = self
            .get(
                &format!("{}/me/assignments?$top=1&$select=id", self.beta),
                &[],
            )
            .await;
        println!("GET beta education/me/assignments: {}", beta.summary());

        let mut pairs: Vec<(bool, String, String)> = assignments
            .iter()
            .filter_map(|assignment| {
                Some((
                    assignment.get("status")?.as_str()? != "assigned",
                    assignment.get("classId")?.as_str()?.to_owned(),
                    assignment.get("id")?.as_str()?.to_owned(),
                ))
            })
            .collect();
        pairs.sort_by_key(|(later, ..)| *later);
        pairs
            .into_iter()
            .map(|(_, class_id, assignment_id)| (class_id, assignment_id))
            .collect()
    }

    async fn read_assignment(&self, class_id: &str, assignment_id: &str) {
        let base = format!("{}/classes/{class_id}/assignments/{assignment_id}", self.v1);
        println!("sample assignment:");
        let assignment = self
            .get(&format!("{base}?$expand=resources"), &[PREFER_ALL_STATES])
            .await;
        let present = |key: &str| {
            assignment
                .body
                .get(key)
                .is_some_and(|value| !value.is_null() && value != "")
        };
        let resource_types = types_of(assignment.body.get("resources"), "/resource/@odata.type");
        println!(
            "  GET class assignment: {} status={} instructions={} webUrl={} grading={} resources: {}",
            assignment.summary(),
            assignment
                .body
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("-"),
            present("instructions"),
            present("webUrl"),
            assignment
                .body
                .pointer("/grading/@odata.type")
                .and_then(Value::as_str)
                .unwrap_or("none"),
            tally(&resource_types)
        );
        let editable_copies = assignment
            .body
            .get("resources")
            .and_then(Value::as_array)
            .map(|resources| {
                resources
                    .iter()
                    .filter(|resource| {
                        resource.get("distributeForStudentWork") == Some(&Value::Bool(true))
                    })
                    .count()
            })
            .unwrap_or(0);
        println!("  resources distributed for student work: {editable_copies}");
        if let Some(file_url) = first_file_url(assignment.body.get("resources")) {
            let file = self.get(&format!("{file_url}?$select=id"), &[]).await;
            println!("  GET teacher resource driveItem: {}", file.summary());
        }

        let (answer, submissions) = self
            .get_all(
                &format!("{base}/submissions?$expand=outcomes,resources,submittedResources"),
                &[PREFER_ALL_STATES],
            )
            .await;
        println!(
            "  GET submissions: {} ({} visible)",
            answer.summary(),
            submissions.len()
        );
        let mut statuses = BTreeMap::new();
        let mut outcomes = BTreeMap::new();
        let mut working = 0;
        let mut submitted = 0;
        let mut folders = 0;
        for submission in &submissions {
            let status = submission
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("-");
            *statuses.entry(status.to_owned()).or_default() += 1;
            for (kind, count) in types_of(submission.get("outcomes"), "/@odata.type") {
                *outcomes.entry(kind).or_default() += count;
            }
            working += count_of(submission.get("resources"));
            submitted += count_of(submission.get("submittedResources"));
            if submission
                .get("resourcesFolderUrl")
                .is_some_and(|value| value.is_string())
            {
                folders += 1;
            }
        }
        println!("    status: {}", tally(&statuses));
        println!("    outcomes: {}", tally(&outcomes));
        println!(
            "    resources: {working} working, {submitted} submitted; folders set up: {folders}"
        );
        if let Some(folder) = submissions
            .iter()
            .find_map(|submission| submission.get("resourcesFolderUrl")?.as_str())
            .filter(|url| url.starts_with("https://graph.microsoft.com/"))
        {
            let item = self.get(&format!("{folder}?$select=id"), &[]).await;
            let children = self
                .get(&format!("{folder}/children?$select=id"), &[])
                .await;
            println!(
                "    GET submission folder: {}; children: {} ({} items)",
                item.summary(),
                children.summary(),
                children.items().len()
            );
        }
        let categories = self.get(&format!("{base}/categories"), &[]).await;
        println!(
            "  GET assignment categories: {} ({} items)",
            categories.summary(),
            categories.items().len()
        );
        let rubric = self.get(&format!("{base}/rubric?$select=id"), &[]).await;
        println!("  GET assignment rubric: {}", rubric.summary());
    }

    async fn read_class_extras(&self, class_id: &str) {
        let class = format!("{}/classes/{class_id}", self.v1);
        for (label, url) in [
            (
                "class assignmentCategories",
                format!("{class}/assignmentCategories"),
            ),
            (
                "class assignmentSettings",
                format!("{class}/assignmentSettings"),
            ),
            (
                "beta class modules (Classwork)",
                format!("{}/classes/{class_id}/modules?$select=id,status", self.beta),
            ),
            ("class members", format!("{class}/members?$select=id")),
        ] {
            let answer = self.get(&url, &[]).await;
            println!(
                "GET {label}: {} ({} items)",
                answer.summary(),
                answer.items().len()
            );
        }
    }

    /// Entra client ids registered for the Assignments app, from Graph's app catalog.
    async fn assignments_client_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for (label, url) in [
            (
                "appCatalogs/teamsApps (v1.0)",
                format!(
                    "{GRAPH}/v1.0/appCatalogs/teamsApps?$filter=id eq '{ASSIGNMENTS_APP}'&$expand=appDefinitions"
                ),
            ),
            (
                "appCatalogs/teamsApps (beta)",
                format!(
                    "{GRAPH}/beta/appCatalogs/teamsApps?$filter=id eq '{ASSIGNMENTS_APP}'&$expand=appDefinitions"
                ),
            ),
            (
                "me/teamwork/installedApps",
                format!(
                    "{GRAPH}/v1.0/me/teamwork/installedApps?$expand=teamsAppDefinition&$filter=teamsApp/id eq '{ASSIGNMENTS_APP}'"
                ),
            ),
        ] {
            let answer = self.get(&url, &[]).await;
            let found: Vec<String> = answer
                .items()
                .iter()
                .flat_map(|item| {
                    item.get("appDefinitions")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_else(|| {
                            item.get("teamsAppDefinition")
                                .into_iter()
                                .cloned()
                                .collect()
                        })
                })
                .filter_map(|definition| {
                    definition
                        .pointer("/authorization/clientAppId")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect();
            println!(
                "GET {label}: {} ({} items, {} client ids)",
                answer.summary(),
                answer.items().len(),
                found.len()
            );
            ids.extend(found);
        }
        ids
    }

    /// Where the Assignments tab would load from. Hosts only.
    async fn assignments_hosting(&self) {
        let url = format!(
            "{GRAPH}/beta/appCatalogs/teamsApps?$filter=id eq '{ASSIGNMENTS_APP}'&$expand=appDefinitions"
        );
        let answer = self.get(&url, &[]).await;
        let definition = answer
            .items()
            .first()
            .and_then(|app| app.pointer("/appDefinitions/0").cloned());
        match definition {
            Some(definition) => {
                let permissions = definition
                    .pointer("/authorization/requiredPermissionSet/resourceSpecificPermissions")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                println!(
                    "manifest found: version={} resource-specific permissions={permissions}",
                    definition
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("-")
                );
            }
            None => println!(
                "manifest not readable with this token ({})",
                answer.summary()
            ),
        }
        println!(
            "embedding needs a TeamsJS host and the tab's content URL; checked in phase 2, not by this probe"
        );
    }
}

fn next_link(body: &Value) -> Option<String> {
    body.get("@odata.nextLink")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn count_of(list: Option<&Value>) -> usize {
    list.and_then(Value::as_array).map(Vec::len).unwrap_or(0)
}

/// Counts the `@odata.type` values at `pointer` in each element of `list`.
fn types_of(list: Option<&Value>, pointer: &str) -> BTreeMap<String, usize> {
    let mut kinds = BTreeMap::new();
    for item in list.and_then(Value::as_array).into_iter().flatten() {
        let kind = item
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or("-")
            .trim_start_matches("#microsoft.graph.")
            .to_owned();
        *kinds.entry(kind).or_default() += 1;
    }
    kinds
}

fn first_file_url(resources: Option<&Value>) -> Option<String> {
    resources?
        .as_array()?
        .iter()
        .find_map(|resource| resource.pointer("/resource/fileUrl")?.as_str())
        .filter(|url| url.starts_with(GRAPH))
        .map(str::to_owned)
}

fn tally(counts: &BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "none".to_owned();
    }
    counts
        .iter()
        .map(|(key, count)| format!("{key}={count}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_with(claims: &str) -> String {
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}.sig", engine.encode("{}"), engine.encode(claims))
    }

    #[test]
    fn reads_scope_names_from_the_token() {
        let token = token_with(r#"{"scp":"User.Read EduAssignments.ReadBasic"}"#);
        assert_eq!(scopes_of(&token), ["EduAssignments.ReadBasic", "User.Read"]);
        assert!(scopes_of("not-a-token").is_empty());
    }

    #[test]
    fn error_text_keeps_only_codes() {
        let text = "invalid_client: AADSTS700016: Application was not found in the directory 'Contoso School'";
        assert_eq!(error_code(text), "invalid_client AADSTS700016");
        assert_eq!(
            error_code("the app is not granted .default"),
            "scope not granted"
        );
        assert_eq!(error_code("tenant Contoso failed"), "error");
    }

    #[test]
    fn answer_summary_names_graph_error_codes() {
        let answer = Answer {
            status: 403,
            body: serde_json::json!({"error": {"code": "AccessDenied", "message": "secret detail"}}),
        };
        assert_eq!(answer.summary(), "403 AccessDenied");
    }
}
