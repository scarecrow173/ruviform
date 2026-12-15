import { pathToFileURL } from 'node:url';
import { check } from './native-common.mjs';
import { auditClapPair } from './audit-pair.mjs';

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-clap-pair.mjs NEW_OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await auditClapPair(process.argv[2])));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode=1;
  }
}
