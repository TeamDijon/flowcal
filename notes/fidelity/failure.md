# Fidelity: when a run goes wrong (Flow's docs, 2026-11-23)

Sources, read 2026-11-23:
- help.shopify.com/en/manual/shopify-flow/reference/actions/send-http-request ("send-http");
- …/create/troubleshoot ("troubleshoot");
- …/manage/monitor ("monitor");
- …/manage/manual-retry ("retry");
- …/reference/triggers/workflow-error-occurred ("error trigger");
- shopify.dev/docs/apps/build/flow/actions/endpoints ("endpoints").

| Row | Flow | Flowcal | Kit |
|---|---|---|---|
| Send HTTP request's error settings | Per class, 4XX and "5XX or 429": Retry, Fail or Ignore. Retry is "for up to 24 hours until receiving a different response code or timing out"; a timeout while retrying "fails the workflow run, and doesn't take subsequent workflow actions"; Ignore continues the run [doc send-http] | The scenario's matching answers are the attempts, in order. Retry takes the next answer with another code; with none, the step fails after the window (the run FAILED). 429 is judged by on_server_error. Fail fails the run; Ignore goes on with the answer. `outbox[].attempts` counts the attempts | failure.json |
| The retry schedule | "increasing from the previous delay"; "Every workflow section has a combined upper execution limit of 36 hours" [doc troubleshoot]; Send HTTP request says 24 hours [doc send-http] | No clock advance between attempts: Flowcal counts them and does not time them [I] | — |
| An app's action endpoint | 202 and 5XX resent "at increasing intervals for up to 36 hours"; 429 with Retry-After resent after it (5 to 3600 s); other 4XX not resent [doc endpoints] | App actions are recorded, never called (apps.md): no answer code, so no retry | — |
| Shopify's own actions (tags, metafields…) | Transient errors "are retried until they either succeed or reach a timeout limit"; permanent ones are not ("Fields: id are required but are empty") [doc troubleshoot] | A store error (userErrors, a missing resource) fails the step at once: the fixture store and lsf give no transient errors [I] | — |
| A run that fails part-way | "the workflow run is marked as failed" [doc troubleshoot]; the steps after the failing one are not taken [doc send-http]. Run statuses listed: In progress, Waiting, Rate limited, Canceled, Completed [doc monitor] | FAILED. The failing step's branch stops. A parallel branch runs: Flow's troubleshooting advises parallel branches so one failing step does not block another; whether the store runs them is not stated [I]. Flowcal's statuses: COMPLETED, FAILED, SUSPENDED (Waiting) | failure.json |
| Manual retry | "Retry run" reruns with the "same trigger data as the original run" and "will fetch the latest data from Get data actions"; only when the run is not running or waiting and the workflow is active [doc retry] | Not modelled: a scenario can fire the same event again. `getWorkflowRunData.retryAttemptCount` stays 0 | — |
| Many events at once | Order and concurrency not stated. "Workflows typically run at exactly the same time as a triggering event or shortly afterwards" [doc monitor]; more than 10 active workflows on one trigger draws a warning | A scenario fires runs in timeline order; the runs of one event in workflow order, each loading its resource before any writes (the snapshot rule, cascade.md) [I] | scenario.json, cascade.json |
| Workflow error occurred | Runs "only one time per workflow version within 7 days" [doc error trigger] | Fired directly by event; Flowcal does not count errors or apply the 7 days [I] | resources.json |

Probe lines for a later oracle (wave 6 writes on the store; these need a draft and test events):
1. Send HTTP request to an endpoint that answers 503 then 200, with Retry on 5XX: the step run's attempts, and the
   delays between them.
2. The same with 503 throughout: the run's status after 24 hours (or 36), and the error text.
3. A workflow with two parallel branches, one failing (Fail on a 400): does the other branch run? The run's status.
4. Two events for one workflow in the same second: the runs' order in run history, and whether they overlap.
5. "Retry run" on a failed run: which steps run again, and retryAttemptCount in Get workflow run data.
6. Add order tags on a deleted order: the error, and whether Flow retries it.
