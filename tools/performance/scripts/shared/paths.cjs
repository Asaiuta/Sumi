"use strict";

const path = require("node:path");

const performanceRoot = path.resolve(__dirname, "..", "..");
const repositoryRoot = path.resolve(performanceRoot, "..", "..");

module.exports = { performanceRoot, repositoryRoot };
