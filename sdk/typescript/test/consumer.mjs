// Copied into the isolated consumer of the packed npm archive.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as sdk from "@lekalo/adapter-sdk";

const request = sdk.decodeRequest(readFileSync("request.json", "utf8"));
const response = sdk.decodeResponse(readFileSync("response.json", "utf8"));
assert.equal(request.ok, true);
assert.equal(response.ok, true);
assert.equal(sdk.validateRequest(request.value).ok, true);
console.log("consumer-ok");
