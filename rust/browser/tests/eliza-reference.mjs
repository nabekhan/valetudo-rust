// Exercise the installed reference implementation without loading the app.
import ElizaBot from "eliza-as-promised";
import data from "eliza-as-promised/lib/elizadata.js";
const prompts=new Set(["", "hello","hello!", "I'm sad", "I can't see you",
    "my father", "my father", "unrecognized", "some more", "but goodbye",
    "nonsense -- done", "No one sees me", "we are alike", "my own mind",
    "what about your friends?", "I am   happy", "I’m not sure", "I think I can"]);
for(const [keyword,,rules] of data.elizaKeywords){
    prompts.add(keyword);
    for(const [source] of rules){
        for(const slot of ["my dog","you",""]){
            const text=source.replace(/^\$\s*/,"").replace(/@(\w+)/g,(_,key)=>data.elizaSynons[key][0])
                .replaceAll("*"," "+slot+" ").trim().replace(/\s+/g," ");
            prompts.add(text);
        }
    }
}
const cases=[];
for(const draw of [0,0.5,0.999]){
    Math.random=()=>draw;
    const bot=new ElizaBot();
    const dialogue=[];
    for(const prompt of prompts){
        const {reply,final}=await bot.getResponse(prompt);
        dialogue.push([prompt,reply||final,!!final]);
        if(final)bot.reset();
    }
    cases.push(dialogue);
}
process.stdout.write(JSON.stringify(cases));
