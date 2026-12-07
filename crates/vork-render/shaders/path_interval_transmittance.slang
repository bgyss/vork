#ifdef VORK_PATH_CONTEXT
// Accumulate transmission between cursor and segment.end in the current medium.
#if VORK_PATH_HETEROGENEOUS
        if(!segment.valid) {return float3(0.);}
        if(segment.exponential) {
            let tau=height_tau(segment,origin+direction*cursor,direction,segment.end-cursor,segment.end==REG_FP32_MAX);
            attenuation*=exp(-tau);
            if(!any(attenuation>float3(0.))) {return float3(0.);}
        }
        if(segment.varying) {
            let validate_only=segment.majorant<=0. && !segment.exponential;
            float candidate=segment.end,proposal_rate=0.;
            if(segment.majorant>0.) candidate=next_medium_proposal(segment,origin,direction,cursor,segment.end,false,proposal_rate,rng VORK_WORK_ARGUMENT);
            else if(validate_only) candidate=lerp(cursor,segment.end,path_random(rng));
            // A zero bound still requires one coefficient validation, even if
            // rounding places the sample exactly at the interval endpoint.
            let ratio_proposals_limit=medium_distance_steps(cursor,segment.end);
            for(uint trips=0u;;trips++) {
                if(!validate_only && !(candidate<segment.end)) break;
                if(loop_exhausted(trips,ratio_proposals_limit,REG_LOOP_SITE_RATIO_PROPOSALS)) {return float3(0.);}
                let point=medium_at(segment,origin+direction*candidate VORK_WORK_ARGUMENT);
                if(!point.valid) {return float3(0.);}
                if(validate_only) break;
                attenuation*=float3(1.)-medium_finite_extinction(point)/proposal_rate;
                if(!any(attenuation>float3(0.))) {return float3(0.);}
                candidate=next_medium_proposal(segment,origin,direction,candidate,segment.end,false,proposal_rate,rng VORK_WORK_ARGUMENT);
            }
        }else
#endif
        {attenuation*=segment.end==REG_FP32_MAX ? medium_infinite_transmittance(segment.extinction) : exp(-segment.extinction*(segment.end-cursor));}
#endif
