---
section: Fixed
issues: [#38]
---
- **An unknown Terraform organization answers in the form Terraform reads** (#38). `GET /api/terraform/remote/v2/organizations/{org}` returned the general Artifactory error; it now returns a JSON:API `404` that names the organization, the same for one that does not exist and one the caller may not see.
